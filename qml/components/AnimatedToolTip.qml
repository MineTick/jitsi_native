import QtQuick
import QtQuick.Controls.Basic

ToolTip {
    delay: 350
    padding: 8
    horizontalPadding: 12
    palette.toolTipText: "#f7f7ff"
    background: Rectangle { radius: 8; color: "#333650"; border.color: "#585b81" }
    enter: Transition {
        Tween { property: "opacity"; from: 0; to: 1; ms: 120 }
        Tween { property: "scale"; from: 0.96; to: 1; ms: 150 }
    }
    exit: Transition { Tween { property: "opacity"; to: 0; ms: 100 } }
}
