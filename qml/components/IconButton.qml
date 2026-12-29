import QtQuick
import QtQuick.Controls.Basic

AbstractButton {
    id: root

    property string iconName: ""
    property int iconSize: 24
    property color iconColor: "#ffffff"
    property color backgroundColor: "transparent"
    property int backgroundRadius: 22
    readonly property bool showBackground: backgroundColor.a > 0
    property color borderColor: "transparent"
    property int borderWidth: 0

    implicitWidth: 44
    implicitHeight: 44
    padding: 0

    background: Rectangle {
        color: root.showBackground ? root.backgroundColor : "#56587c"
        radius: root.backgroundRadius
        border.color: root.visualFocus ? "white" : root.borderColor
        border.width: root.visualFocus ? 2 : root.borderWidth
        opacity: root.showBackground ? (root.down ? 0.75 : 1)
            : root.down ? 0.55 : root.hovered || root.visualFocus ? 0.32 : 0
        Behavior on color { Tween { ms: 120 } }
        Behavior on opacity { Tween { ms: 120 } }
    }

    scale: down ? 0.9 : hovered ? 1.05 : 1
    Behavior on scale { Tween { ms: 120 } }

    contentItem: Glyph {
        name: root.iconName
        size: root.iconSize
        color: root.iconColor
        Behavior on color { Tween { ms: 120 } }
    }

    ToolTip {
        visible: root.visible && root.enabled && root.text !== "" && (root.hovered || root.visualFocus)
        text: root.text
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
}
