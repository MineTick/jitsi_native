import QtQuick
import QtQuick.Controls.Basic

Dialog {
    id: root
    parent: Overlay.overlay
    anchors.centerIn: parent
    modal: true
    focus: true
    background: Rectangle { color: "#141414"; radius: 18; border.color: "#3d3d3d" }
    Overlay.modal: Rectangle {
        color: "#99070812"
        Behavior on opacity { Tween { ms: 150 } }
    }
    enter: Transition {
        Tween { property: "opacity"; from: 0; to: 1; ms: 180 }
        Tween { property: "scale"; from: 0.96; to: 1 }
    }
    exit: Transition {
        Tween { property: "opacity"; to: 0; ms: 150 }
        Tween { property: "scale"; to: 0.98; ms: 150 }
    }
}
