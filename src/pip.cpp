#include "xdg-shell.h"
#include "xx-pip-v1.h"
#include <QGuiApplication>
#include <QPlatformSurfaceEvent>
#include <QWindow>
#include <QtWaylandClient/private/qwaylanddisplay_p.h>
#include <QtWaylandClient/private/qwaylandinputdevice_p.h>
#include <QtWaylandClient/private/qwaylandshellintegration_p.h>
#include <QtWaylandClient/private/qwaylandwindow_p.h>

namespace {
using namespace QtWaylandClient;
class PipSurface final : public QWaylandShellSurface {
  xdg_surface *surface;
  xx_pip_v1 *pip;
  QSize bounds, requested;
  bool mapped = false;

  static void configure(void *self, xdg_surface *surface, uint32_t serial) {
    auto &view = *static_cast<PipSurface *>(self);
    xdg_surface_ack_configure(surface, serial);
    if (view.mapped) {
      view.applyConfigureWhenPossible();
    } else {
      view.mapped = true;
      view.applyConfigure();
      view.window()->updateExposure();
    }
  }

public:
  PipSurface(QWaylandWindow *win, xdg_wm_base *wm, xx_pip_shell_v1 *shell)
      : QWaylandShellSurface(win),
        surface(xdg_wm_base_get_xdg_surface(wm, win->wlSurface())),
        pip(xx_pip_shell_v1_get_pip(shell, surface)) {
    static const xdg_surface_listener xdg{configure};
    static const xx_pip_v1_listener events{
        [](void *p, xx_pip_v1 *) {
          auto *w = static_cast<PipSurface *>(p)->window()->window();
          QMetaObject::invokeMethod(w, &QWindow::close, Qt::QueuedConnection);
        },
        [](void *p, xx_pip_v1 *, int w, int h) {
          static_cast<PipSurface *>(p)->bounds = QSize(w, h);
        },
        [](void *p, xx_pip_v1 *, int w, int h) {
          static_cast<PipSurface *>(p)->requested = QSize(w, h);
        }};
    xdg_surface_add_listener(surface, &xdg, this);
    xx_pip_v1_add_listener(pip, &events, this);
    xx_pip_v1_set_app_id(pip, "jitsi-native");
  }

  ~PipSurface() override {
    xx_pip_v1_destroy(pip);
    xdg_surface_destroy(surface);
  }
  bool isExposed() const override { return mapped; }
  void setContentGeometry(const QRect &r) override {
    if (mapped && !r.isEmpty())
      xdg_surface_set_window_geometry(surface, r.x(), r.y(), r.width(),
                                      r.height());
  }
  void applyConfigure() override {
    QSize size = window()->windowContentGeometry().size();
    if (!bounds.isEmpty())
      size = size.boundedTo(bounds);
    if (requested.width() > 0)
      size.setWidth(requested.width());
    if (requested.height() > 0)
      size.setHeight(requested.height());
    resizeFromApplyConfigure(size.grownBy(window()->windowContentMargins()));
    setContentGeometry(window()->windowContentGeometry());
  }
  bool move(QWaylandInputDevice *seat) override {
    if (!mapped || !seat)
      return false;
    xx_pip_v1_move(pip, seat->wl_seat(), getSerial(seat));
    return true;
  }
  bool resize(QWaylandInputDevice *seat, Qt::Edges edges) override {
    if (!mapped || !seat)
      return false;
    uint32_t edge = (edges.testFlag(Qt::LeftEdge)    ? 4
                     : edges.testFlag(Qt::RightEdge) ? 8
                                                     : 0) |
                    (edges.testFlag(Qt::TopEdge)      ? 1
                     : edges.testFlag(Qt::BottomEdge) ? 2
                                                      : 0);
    xx_pip_v1_resize(pip, seat->wl_seat(), getSerial(seat), edge);
    return true;
  }
};

class PipShell final : public QObject, public QWaylandShellIntegration {
  xdg_wm_base *wm = nullptr;
  xx_pip_shell_v1 *shell = nullptr;

public:
  ~PipShell() override {
    if (shell)
      xx_pip_shell_v1_destroy(shell);
    if (wm)
      xdg_wm_base_destroy(wm);
  }
  bool initialize(QWaylandDisplay *display) override {
    for (const auto &global : display->globals()) {
      if (!shell && global.interface == "xx_pip_shell_v1")
        shell = static_cast<xx_pip_shell_v1 *>(wl_registry_bind(
            global.registry, global.id, &xx_pip_shell_v1_interface, 1));
      if (!wm && global.interface == "xdg_wm_base") {
        wm = static_cast<xdg_wm_base *>(wl_registry_bind(
            global.registry, global.id, &xdg_wm_base_interface, 1));
        static const xdg_wm_base_listener listener{
            [](void *, xdg_wm_base *base, uint32_t serial) {
              xdg_wm_base_pong(base, serial);
            }};
        xdg_wm_base_add_listener(wm, &listener, nullptr);
      }
    }
    return wm && shell;
  }
  QWaylandShellSurface *createShellSurface(QWaylandWindow *win) override {
    return new PipSurface(win, wm, shell);
  }
  bool eventFilter(QObject *object, QEvent *event) override {
    if (event->type() == QEvent::PlatformSurface &&
        static_cast<QPlatformSurfaceEvent *>(event)->surfaceEventType() ==
            QPlatformSurfaceEvent::SurfaceCreated &&
        object->objectName() == "screenPipWindow") {
      if (auto *win = qobject_cast<QWindow *>(object)) {
        auto *platform = dynamic_cast<QWaylandWindow *>(win->handle());
        if (platform && !platform->shellSurface() &&
            initialize(platform->display()))
          platform->setShellIntegration(this);
      }
    }
    return false;
  }
};
} // namespace

std::unique_ptr<QObject> install_pip(QGuiApplication &app) {
  if (!app.platformName().startsWith("wayland"))
    return {};
  auto pip = std::make_unique<PipShell>();
  app.installEventFilter(pip.get());
  return pip;
}
