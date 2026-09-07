// N-API addon wrapping the vendored DroidCam network protocol
// (dev47apps/droidcam-obs-plugin @ ddfa8880451f088e19b0358635922cf000bcda6d,
// see ../vendor/) so this app's video ingest uses the same TCP handshake and
// packet framing as the official DroidCam OBS plugin, instead of a
// hand-rolled reimplementation.

#include <napi.h>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <string>
#include <thread>
#include <tuple>
#include <utility>
#include <vector>

#include "net.h"
#include "buffer_util.h"

namespace {

constexpr size_t kHeaderSize = 12;              // matches plugin.h HEADER_SIZE
constexpr uint64_t kNoPts = UINT64_MAX;         // matches plugin.h NO_PTS
constexpr size_t kMaxPacket = 16u * 1024 * 1024; // matches source.cc MAXPACKET

} // namespace

class DroidCamClient : public Napi::ObjectWrap<DroidCamClient> {
public:
  static Napi::Function GetClass(Napi::Env env) {
    return DefineClass(env, "DroidCamClient", {
      InstanceMethod("connect", &DroidCamClient::Connect),
      InstanceMethod("disconnect", &DroidCamClient::Disconnect)
    });
  }

  explicit DroidCamClient(const Napi::CallbackInfo& info)
    : Napi::ObjectWrap<DroidCamClient>(info) {}

  ~DroidCamClient() {
    StopAndJoin();
  }

  Napi::Value Connect(const Napi::CallbackInfo& info) {
    Napi::Env env = info.Env();

    StopAndJoin();

    std::string host = info[0].As<Napi::String>().Utf8Value();
    uint16_t port = static_cast<uint16_t>(info[1].As<Napi::Number>().Uint32Value());
    std::string format = info[2].As<Napi::String>().Utf8Value();
    int width = info[3].As<Napi::Number>().Int32Value();
    int height = info[4].As<Napi::Number>().Int32Value();
    Napi::Function onPacket = info[5].As<Napi::Function>();
    Napi::Function onStatus = info[6].As<Napi::Function>();

    tsfnPacket_ = Napi::ThreadSafeFunction::New(
      env, onPacket, "DroidCamPacket", 0, 1);
    tsfnStatus_ = Napi::ThreadSafeFunction::New(
      env, onStatus, "DroidCamStatus", 0, 1);

    stopFlag_.store(false);
    thread_ = std::thread(&DroidCamClient::RunLoop, this, host, port, format, width, height);

    return env.Undefined();
  }

  Napi::Value Disconnect(const Napi::CallbackInfo& info) {
    StopAndJoin();
    return info.Env().Undefined();
  }

private:
  void StopAndJoin() {
    stopFlag_.store(true);
    if (sock_ != INVALID_SOCKET) {
      net_close(sock_);
    }
    if (thread_.joinable()) {
      thread_.join();
    }
  }

  // Sleeps in ~20ms increments checking stopFlag_. Returns false if a stop
  // was requested mid-sleep so callers can skip the trailing `continue` and
  // fall straight through to loop-exit cleanup, keeping Disconnect() from
  // blocking for the full backoff window.
  bool SleepInterruptible(int ms) {
    int waited = 0;
    while (waited < ms) {
      if (stopFlag_.load()) return false;
      int chunk = (ms - waited) < 20 ? (ms - waited) : 20;
      std::this_thread::sleep_for(std::chrono::milliseconds(chunk));
      waited += chunk;
    }
    return !stopFlag_.load();
  }

  void RunLoop(std::string host, uint16_t port, std::string format, int width, int height) {
    while (!stopFlag_.load()) {
      if (sock_ == INVALID_SOCKET) {
        sock_ = net_connect(host.c_str(), nullptr, port);
        if (sock_ == INVALID_SOCKET) {
          EmitStatus("error", "connect failed");
          if (!SleepInterruptible(2000)) break;
          continue;
        }
        set_recv_buf_len(sock_, 65536 * 4); // matches source.cc video_thread

        char req[256];
        int reqLen = snprintf(req, sizeof(req),
          "GET /v5/video/%s/%dx%d/port/0/os/win10.0.22631/obs//client/721/nonce/5912/",
          format.c_str(), width, height);
        // NOTE: field set intentionally matches the confirmed-working v1.3.25
        // request exactly (no `hdr` segment, empty `obs`, client id `721`) —
        // see plan Assumptions.
        if (net_send_all(sock_, req, static_cast<size_t>(reqLen)) <= 0) {
          net_close(sock_); sock_ = INVALID_SOCKET;
          EmitStatus("error", "handshake send failed");
          if (!SleepInterruptible(2000)) break;
          continue;
        }
        EmitStatus("connected", "");
        continue;
      }

      uint8_t header[kHeaderSize];
      if (net_recv_all(sock_, header, kHeaderSize) != static_cast<ssize_t>(kHeaderSize)) {
        net_close(sock_); sock_ = INVALID_SOCKET;
        EmitStatus("disconnected", "read timeout/error");
        if (!SleepInterruptible(2000)) break;
        continue;
      }
      uint64_t pts = buffer_read64be(header);
      uint32_t len = buffer_read32be(header + 8);
      if (len == 0 || len > kMaxPacket) {
        net_close(sock_); sock_ = INVALID_SOCKET;
        EmitStatus("disconnected", "invalid frame length");
        if (!SleepInterruptible(2000)) break;
        continue;
      }
      std::vector<uint8_t> payload(len);
      if (net_recv_all(sock_, payload.data(), len) != static_cast<ssize_t>(len)) {
        net_close(sock_); sock_ = INVALID_SOCKET;
        EmitStatus("disconnected", "read timeout/error");
        if (!SleepInterruptible(2000)) break;
        continue;
      }
      EmitPacket(pts == kNoPts, pts, std::move(payload));
    }
    if (sock_ != INVALID_SOCKET) { net_close(sock_); sock_ = INVALID_SOCKET; }
    tsfnPacket_.Release();
    tsfnStatus_.Release();
  }

  void EmitStatus(std::string status, std::string message) {
    auto* data = new std::pair<std::string, std::string>(std::move(status), std::move(message));
    tsfnStatus_.BlockingCall(data, [](Napi::Env env, Napi::Function jsCallback, std::pair<std::string, std::string>* pair) {
      jsCallback.Call({
        Napi::String::New(env, pair->first),
        Napi::String::New(env, pair->second)
      });
      delete pair;
    });
  }

  void EmitPacket(bool isConfig, uint64_t pts, std::vector<uint8_t> payload) {
    auto* data = new std::tuple<bool, uint64_t, std::vector<uint8_t>>(
      isConfig, pts, std::move(payload));
    tsfnPacket_.BlockingCall(data, [](Napi::Env env, Napi::Function jsCallback, std::tuple<bool, uint64_t, std::vector<uint8_t>>* tup) {
      bool isConfig = std::get<0>(*tup);
      uint64_t pts = std::get<1>(*tup);
      std::vector<uint8_t>& payload = std::get<2>(*tup);
      jsCallback.Call({
        Napi::Boolean::New(env, isConfig),
        Napi::BigInt::New(env, pts),
        Napi::Buffer<uint8_t>::Copy(env, payload.data(), payload.size())
      });
      delete tup;
    });
  }

  std::thread thread_;
  std::atomic<bool> stopFlag_{false};
  socket_t sock_ = INVALID_SOCKET;
  Napi::ThreadSafeFunction tsfnPacket_;
  Napi::ThreadSafeFunction tsfnStatus_;
};

Napi::Object Init(Napi::Env env, Napi::Object exports) {
  net_init();
  exports.Set("DroidCamClient", DroidCamClient::GetClass(env));
  return exports;
}

NODE_API_MODULE(droidcam_client, Init)
