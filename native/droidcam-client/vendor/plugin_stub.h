// Minimal logging stub standing in for droidcam-obs-plugin's plugin.h so the
// vendored net.cc (dev47apps/droidcam-obs-plugin @ ddfa8880451f088e19b0358635922cf000bcda6d)
// compiles without pulling in libobs. net.cc's behavior is unmodified.
#pragma once
#include <cstdio>
#define elog(fmt, ...) fprintf(stderr, "[DroidCamClient] " fmt "\n", ##__VA_ARGS__)
#define dlog(fmt, ...)
#define ilog(fmt, ...) fprintf(stderr, "[DroidCamClient] " fmt "\n", ##__VA_ARGS__)
