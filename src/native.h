#pragma once
#include "rust/cxx.h"
#include <QString>
#include <memory>

struct Events;
void test_video_recovery(Events &events);
typedef struct _GstElement GstElement;
struct AudioChange;
struct AudioOptions;
struct MediaData;
struct ScreenShare;
std::shared_ptr<ScreenShare> new_screen_share();
bool screen_paused(const ScreenShare &share);
void pause_screen(const std::shared_ptr<ScreenShare> &share, bool paused);
class Media {
  std::unique_ptr<MediaData> d;
  void source(unsigned channel, bool enabled, const std::string &device,
              std::shared_ptr<ScreenShare> share = {});

public:
  Media(rust::Box<Events> events, AudioOptions options);
  ~Media();
  bool enable_h264(uint8_t level, uint8_t extra_vp8);
  bool receive_h264(uint8_t pt, uint8_t level);
  bool enable_desktop(uint8_t pt, bool hevc, bool send);
  void track(bool video, uint8_t pt, uint32_t ssrc, uint32_t opus_bitrate,
             bool stereo, uint8_t red);
  void volume(uint32_t ssrc, uint32_t percent);
  bool chime(rust::Slice<const uint8_t> pcm, bool chat);
  void remote_video(uint32_t ssrc, bool active);
  void stats();
  bool adapt(uint8_t viewer_limit, bool try_udp = false);
  void test_feedback();
  rust::String negotiate(rust::Str offer, bool loopback);
  rust::String test_offer();
  void answer(rust::Str sdp);
  void candidate(uint32_t index, rust::Str value);
  void capture(bool video, bool enabled);
  void quality(uint32_t height);
  void refresh_screen();
  void prepare_screen(bool selecting);
  void update_audio(AudioChange change);
  void filters(bool echo, bool noise);
  void recalculate_latency();
  void test_sources(bool network, uint32_t audio_ssrc, uint32_t desktop_ssrc,
                    uint32_t screen_fps);
  void test_microphone();
  void test_speakers();
  void test_video_sources(bool enabled);
  bool test_video_idle() const;
  void test_echo(bool stereo, bool burst);
  void test_red(bool network);
  void screen(int32_t fd, uint32_t node, uint64_t serial,
              std::shared_ptr<ScreenShare> share);
  void ice_server(rust::Str uri, bool relay_only);
};
std::unique_ptr<Media> new_media(rust::Box<Events> events,
                                 AudioOptions options);
void init_gst();
int32_t frame_height(uint32_t id, int32_t width, int32_t height);
rust::String audio_devices();
AudioOptions audio_options();
AudioChange save_audio_devices(rust::Str input, rust::Str output, bool sounds,
                               bool chat_sounds, AudioOptions options);
void play_sound(rust::Slice<const uint8_t> wav, bool chat);
int run_desktop(bool check);
void copy_text(const QString &link);
class QImage;
QImage clipboard_image();
QByteArray screenshot_png(const QImage &image, bool preview);
QString random_room();
QString udp_hint_path();
QString save_frame(uint32_t ssrc);
bool save_download(rust::Str path, rust::Slice<const uint8_t> data);
rust::String preview_image(rust::Slice<const uint8_t> data);
