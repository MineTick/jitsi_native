#pragma once
#include <atomic>
#include <cmath>
#include <gst/app/gstappsrc.h>
#include <iterator>

// Loopback fixture for Media::test_echo. The filter itself lives in echo.rs
struct EchoRoom {
  GstElement *mic;
  bool stereo, burst;
  unsigned lag(unsigned frame) const {
    // Some devices change their latency while the speakers are idle
    return (frame < 300 || (burst && frame >= 840)) == stereo ? 48217 : 2619;
  }
  float delay[50000]{};
  std::atomic<double> power[1160]{};
  unsigned count = 0;
  ~EchoRoom() { gst_object_unref(mic); }
  static void reflect(GstElement *, GstBuffer *buf, GstPad *, EchoRoom *ctx) {
    float block[960];
    if (gst_buffer_extract(buf, 0, block, sizeof block) != sizeof block)
      return;
    const unsigned lag = ctx->lag(ctx->count);
    double energy = 0;
    double level = 0;
    if (ctx->count >= 600 && ctx->count < 680)
      level = 0.25;
    if (ctx->count >= 850 && ctx->count < 880)
      level = 0.065;
    if (ctx->count >= 1110)
      level = 0.125;
    for (unsigned i = 0; i < 480; ++i) {
      float local = level * std::sin(i * 2 * G_PI / 60);
      const auto pos = ctx->count * 480 + i;
      ctx->delay[pos % 50000] = 0.25f * (block[2 * i] + block[2 * i + 1]);
      const auto heard = pos + 50000 - lag;
      const float echo =
          ctx->delay[heard % 50000] + 0.3f * ctx->delay[(heard - 713) % 50000];
      energy += echo * echo;
      block[2 * i] = block[2 * i + 1] = local + echo;
    }
    if (ctx->count < std::size(ctx->power))
      ctx->power[ctx->count] = energy / 480;
    ++ctx->count;
    auto *copy = gst_buffer_new_memdup(block, sizeof block);
    GST_BUFFER_DURATION(copy) = GST_BUFFER_DURATION(buf);
    gst_app_src_push_buffer(GST_APP_SRC(ctx->mic), copy);
  }
};
