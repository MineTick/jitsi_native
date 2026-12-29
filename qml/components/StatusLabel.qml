import QtQuick
import QtQuick.Controls.Basic

Label {
    id: root
    required property string message
    property real offset: 0
    textFormat: Text.PlainText
    opacity: message ? 1 : 0
    transform: Translate { y: 5 * (1 - root.opacity) + root.offset }
    Behavior on opacity { Tween { ms: 150 } }
    Behavior on color { Tween { ms: 150 } }

    // Keep the last line until it has faded out
    onMessageChanged: {
        if (message) {
            if (text && visible)
                replaceLine.restart()
            text = message
        }
    }
    onOpacityChanged: if (!opacity && !message) text = ""
    Tween {
        id: replaceLine
        target: root
        property: "offset"
        from: 4
        to: 0
        ms: 150
    }
}
