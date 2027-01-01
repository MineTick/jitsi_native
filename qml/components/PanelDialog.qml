import QtQuick
import QtQuick.Controls.Basic

Dialog {
    id: root
    parent: Overlay.overlay
    anchors.centerIn: parent
    modal: true
    focus: true
    background: Rectangle { color: Theme.surface; radius: 18; border.color: Theme.borderColor }
    Overlay.modal: Rectangle {
        color: "#99070812"
        Behavior on opacity {
            id: dimmer
            Tween { duration: dimmer.targetValue ? Theme.durationReveal : Theme.durationDismiss }
        }
    }
    enter: Transition {
        Tween { property: "opacity"; from: 0; to: 1; duration: Theme.durationReveal }
        Tween { property: "scale"; from: 0.96; to: 1; duration: Theme.durationReveal }
    }
    exit: Transition {
        Tween { property: "opacity"; to: 0; duration: Theme.durationDismiss }
        Tween { property: "scale"; to: 0.98; duration: Theme.durationDismiss }
    }
}
