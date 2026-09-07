import { createRequire } from 'module';
import path from 'path';
import fs from 'fs';
import { EventEmitter } from 'events';
import { StreamConfig } from '../shared/types';

export interface VideoPacket {
  pts: bigint;
  isConfig: boolean;
  data: Buffer;
}

interface NativeDroidCamClient {
  connect(
    host: string,
    port: number,
    format: string,
    width: number,
    height: number,
    onPacket: (isConfig: boolean, pts: bigint, data: Buffer) => void,
    onStatus: (status: 'connected' | 'disconnected' | 'error', message: string) => void
  ): void;
  disconnect(): void;
}
interface NativeDroidCamClientCtor {
  new (): NativeDroidCamClient;
}

function resolveAddonPath(): string {
  const candidates = [
    path.join(process.resourcesPath || '', 'native/droidcam-client/droidcam_client.node'),
    path.join(__dirname, '../../native/droidcam-client/addon/build/Release/droidcam_client.node'),
    path.resolve(__dirname, '../native/droidcam-client/addon/build/Release/droidcam_client.node')
  ];
  for (const candidate of candidates) {
    if (candidate && fs.existsSync(candidate)) return candidate;
  }
  return candidates[1];
}
const nativeRequire = createRequire(import.meta.url);

export class DroidCamSocketClient extends EventEmitter {
  private native: NativeDroidCamClient | null = null;
  private isConnected = false;

  private ensureNative(): NativeDroidCamClient {
    if (this.native) return this.native;
    const Ctor = nativeRequire(resolveAddonPath()).DroidCamClient as NativeDroidCamClientCtor;
    this.native = new Ctor();
    return this.native;
  }

  connect(config: StreamConfig): void {
    const format = config.format || 'avc';
    const width = config.width || 1920;
    const height = config.height || 1080;
    try {
      this.ensureNative().connect(
        config.host,
        config.port,
        format,
        width,
        height,
        (isConfig, pts, data) => {
          this.emit('packet', { pts, isConfig, data } as VideoPacket);
        },
        (status, message) => {
          if (status === 'connected') {
            this.isConnected = true;
            this.emit('connected');
          } else if (status === 'disconnected') {
            this.isConnected = false;
            this.emit('disconnected', message || undefined);
          } else {
            this.emit('error', new Error(message || 'DroidCam connection error'));
          }
        }
      );
    } catch (err) {
      this.emit('error', err instanceof Error ? err : new Error(String(err)));
    }
  }

  disconnect(): void {
    this.native?.disconnect();
    this.isConnected = false;
  }

  get connected(): boolean {
    return this.isConnected;
  }
}
