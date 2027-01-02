#pragma once
#include <QtGlobal>
#include <gst/gst.h>

#ifdef Q_OS_MACOS
inline constexpr auto audioSink = "osxaudiosink name=speakerDevice";
#else
inline constexpr auto audioSink = "autoaudiosink";
#endif

void watch_audio(GstElement *pipeline);
void switch_audio(GstElement *pipeline, bool input);
bool soundEnabled(bool chat);
