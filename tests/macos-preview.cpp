#include <QtGui/QGuiApplication>
#include <QtMultimedia/QMediaCaptureSession>
#include <QtMultimedia/QMediaDevices>
#include <QtMultimedia/QVideoSink>

int main(int argc, char **argv) {
  QGuiApplication app(argc, argv);
  if (argc != 2)
    return 1;
  app.setLibraryPaths({QString::fromLocal8Bit(argv[1])});

  // Exercise the packaged backend without starting a camera or microphone.
  QMediaDevices devices;
  QMediaCaptureSession session;
  QVideoSink sink;
  if (!session.platformSession() || !sink.platformVideoSink()) {
    qCritical("Qt camera preview backend unavailable");
    return 1;
  }
  session.setVideoSink(&sink);
  return session.videoSink() == &sink ? 0 : 1;
}
