import QtQuick
import QtQuick.Controls.Basic

PanelDialog {
    id: root
    property real reveal: 0
    anchors.centerIn: null
    // Otherwise Qt shrinks the dialog to fit the visible part of the window
    height: implicitHeight
    x: (parent.width - width) / 2
    y: parent.height - (parent.height + height) * reveal / 2

    component ModalMotion: Tween {
        required property bool opening
        duration: opening ? Theme.durationReveal : Theme.durationDismiss
        easing.type: opening ? Theme.easingType : Easing.InQuad
    }

    Overlay.modal: Rectangle {
        color: "#99070812"
        Behavior on opacity {
            id: dimmer
            ModalMotion { opening: !!dimmer.targetValue }
        }
    }
    enter: Transition { ModalMotion { target: root; property: "reveal"; to: 1; opening: true } }
    exit: Transition { ModalMotion { target: root; property: "reveal"; to: 0; opening: false } }
}
