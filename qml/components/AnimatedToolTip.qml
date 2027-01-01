import QtQuick
import QtQuick.Controls.Basic

ToolTip {
    id: root
    delay: 350
    padding: 8
    horizontalPadding: 12
    palette.toolTipText: Theme.textPrimary
    background: Rectangle { radius: Theme.radiusL; color: "#333650"; border.color: "#585b81" }
    enter: Transition {
        Tween { property: "opacity"; from: 0; to: 1 }
        Tween { property: "scale"; from: 0.96; to: 1; easing.type: Easing.OutBack; easing.overshoot: 0.8 }
    }
    exit: Transition { Tween { property: "opacity"; to: 0; easing.type: Easing.InQuad } }
}
