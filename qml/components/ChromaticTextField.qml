import QtQuick
import QtQuick.Controls.Basic

TextField {
    id: root

    property color accentColor: "#72a2ed"
    property bool clearable: false
    property alias iconName: leadingIcon.name

    // The attached window is null until the Item joins the window tree
    readonly property var _win: ApplicationWindow.window

    // Layouts ignore a bare height binding
    implicitHeight: 46
    color: _win ? _win.themeText : "#ffffff"
    placeholderTextColor: _win ? _win.themeTextMuted : "#888888"
    verticalAlignment: TextInput.AlignVCenter

    selectionColor: _win ? _win.withAlpha(accentColor, 0.4) : accentColor
    selectedTextColor: color

    leftPadding: leadingIcon.visible
        ? leadingIcon.x + leadingIcon.width + 10
        : 16
    rightPadding: 16 + clearButton.opacity * (clearButton.width - 2)

    background: Rectangle {
        radius: 8
        color: {
            if (!root._win) return root.accentColor
            const a = root.activeFocus ? 0.30
                : (hoverHandler.hovered ? 0.25 : 0.12)
            return Qt.tint(root._win.themeSurface,
                root._win.withAlpha(root.accentColor, a))
        }
        border.color: {
            if (!root._win) return root.accentColor
            if (root.activeFocus) return root.accentColor
            return root._win.withAlpha(root.accentColor,
                hoverHandler.hovered ? 0.9 : 0.4)
        }
        border.width: (root.activeFocus || hoverHandler.hovered) ? 2 : 1

        Behavior on color { Tween { ms: 150 } }
        Behavior on border.color { Tween { ms: 150 } }
        Behavior on border.width { Tween { ms: 150 } }
    }

    // TextField.hovered is unreliable with the Basic style
    HoverHandler { id: hoverHandler }

    Glyph {
        id: leadingIcon
        size: 22
        visible: name !== ""
        color: root.activeFocus
            ? root.accentColor
            : (root._win ? root._win.withAlpha(root.accentColor, 0.9)
                : root.accentColor)
        anchors {
            left: parent.left
            leftMargin: 16
            verticalCenter: parent.verticalCenter
        }
        Behavior on color { Tween { ms: 150 } }
    }

    IconButton {
        id: clearButton
        text: qsTr("Очистить поле")
        iconName: "close"
        iconSize: 18
        iconColor: root.placeholderTextColor
        implicitWidth: 32
        implicitHeight: 32
        backgroundRadius: 16
        // Disabled fields must not offer editing through the clear button
        enabled: root.clearable && root.enabled && root.text.length > 0
        opacity: enabled ? 1 : 0
        visible: opacity > 0
        Behavior on opacity { Tween { ms: 120 } }
        onClicked: {
            root.clear()
            root.forceActiveFocus()
        }
        anchors {
            right: parent.right
            rightMargin: 8
            verticalCenter: parent.verticalCenter
        }
    }

}
