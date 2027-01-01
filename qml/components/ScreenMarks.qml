pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic

MouseArea {
    id: root
    required property var session
    required property string streamKey
    property double lastSent
    property point start
    property bool dragging
    readonly property int count: points.count
    cursorShape: Qt.CrossCursor
    preventStealing: true
    clip: true

    function sendPoint(mx, my, pin) {
        if (!width || !height || mx < 0 || mx > width || my < 0 || my > height)
            return
        const x = mx / width, y = my / height
        session.mark(streamKey, "local", x, y, pin)
        session.backend.mark(streamKey, x, y, pin)
        lastSent = Date.now()
    }
    onPressed: mouse => {
        start = Qt.point(mouse.x, mouse.y)
        dragging = false
    }
    onPositionChanged: mouse => {
        if (Math.hypot(mouse.x - start.x, mouse.y - start.y) > 4)
            dragging = true
        if (pressed && dragging && Date.now() - lastSent >= 90)
            sendPoint(mouse.x, mouse.y, false)
    }
    onReleased: mouse => sendPoint(mouse.x, mouse.y, !dragging)

    ListModel { id: points }
    Connections {
        target: root.session
        function onMark(key, sender, px, py, pin) {
            if (key !== root.streamKey)
                return
            const index = root.session.find(sender)
            if (index < 0)
                return
            const expiry = Date.now() + (pin ? 8000 : 1100)
            if (!pin) {
                for (let i = 0; i < points.count; ++i) {
                    const point = points.get(i)
                    if (point.sender === sender && !point.pin) {
                        points.set(i, {px, py, expiry})
                        return
                    }
                }
            }
            if (points.count >= 24)
                points.remove(0)
            const label = root.session.displayName(sender, root.session.tiles.get(index).name)
            points.append({sender, px, py, pin, expiry, label})
        }
    }
    Timer {
        running: points.count > 0
        repeat: true
        interval: 100
        onTriggered: {
            for (let i = points.count - 1; i >= 0; --i)
                if (points.get(i).expiry <= Date.now())
                    points.remove(i)
        }
    }
    Repeater {
        model: points
        delegate: Rectangle {
            id: dot
            required property real px
            required property real py
            required property bool pin
            required property string label
            x: root.width * px - width / 2
            y: root.height * py - height / 2
            width: pin ? 24 : 14
            height: width
            radius: width / 2
            border.width: pin ? 4 : 2
            border.color: pin ? "#ff455f" : "white"
            color: pin ? "#33ff455f" : "#ff2544"
            Behavior on x { Theme.QuickFeedback {} }
            Behavior on y { Theme.QuickFeedback {} }
            Component.onCompleted: pulse.start()
            Tween { id: pulse; target: dot; property: "scale"; from: 1.65; to: 1; duration: Theme.durationReveal }
            Label {
                text: dot.label
                textFormat: Text.PlainText
                elide: Text.ElideRight
                padding: 4
                font.pixelSize: 12
                color: "white"
                background: Rectangle { radius: 5; color: "#cc151515" }
                width: Math.min(140, implicitWidth, root.width)
                x: Math.max(-dot.x, Math.min(dot.width, root.width - width - dot.x))
                y: dot.y + dot.height + height > root.height ? -height : dot.height
            }
        }
    }
}
