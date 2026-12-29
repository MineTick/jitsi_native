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
    Behavior on scale { Tween { ms: 120 } }
    Behavior on opacity { Tween { ms: 150 } }

    background: Rectangle {
        radius: 10
        color: root.flat
            ? root.down ? "#525252" : root.hovered ? "#292929" : "transparent"
            : root.down ? "#0056e0" : root.hovered ? "#246fe5" : "#4687ed"
        border.color: root.visualFocus ? "white" : "transparent"
        Behavior on color { Tween { ms: 120 } }
    }
}
