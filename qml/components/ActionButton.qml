import QtQuick
import QtQuick.Controls.Basic

Button {
    id: root
    implicitHeight: 40
    horizontalPadding: flat ? 12 : 18
    font.weight: flat ? Font.Normal : Font.DemiBold
    palette {
        buttonText: "white"
        windowText: "#d9d9d9"
        highlight: "#99bbf3"
    }
    opacity: enabled ? 1 : 0.55
    scale: down ? 0.97 : 1
    Behavior on scale { Theme.QuickFeedback {} }
    Behavior on opacity { Tween {} }

    background: Rectangle {
        radius: 10
        color: root.flat
            ? root.down ? Theme.controlHover : root.hovered ? Theme.backgroundTertiary : "transparent"
            : root.down ? "#0056e0" : root.hovered ? Theme.accentHover : Theme.accent
        border.color: root.visualFocus ? "white" : "transparent"
        Behavior on color { Tween {} }
    }
}
