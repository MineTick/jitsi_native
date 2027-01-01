pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

ColumnLayout {
    id: root
    required property var samples
    required property int windowMs
    required property bool live
    readonly property color receive: "#99bbf3"
    readonly property color send: "#62e2af"
    readonly property int captionWidth: width < 450 ? 114 : 140
    property double now
    property real cursor: -1
    readonly property var point: {
        if (cursor < 0 && !live)
            return null
        const time = cursor < 0 ? now : now - (1 - cursor) * windowMs
        let nearest = null
        let delta = cursor < 0 ? 5000 : 2000
        for (const sample of samples) {
            const distance = Math.abs(time - sample.time)
            if (sample.time >= now - windowMs && distance <= delta) {
                nearest = sample
                delta = distance
            }
        }
        return nearest
    }

    onSamplesChanged: now = Date.now()

    Timer {
        interval: 1000
        running: root.visible
        repeat: true
        triggeredOnStart: true
        onTriggered: {
            const time = Date.now()
            if (time - root.now >= interval)
                root.now = time
        }
    }

    RowLayout {
        spacing: 14
        Layout.fillWidth: true
        Label {
            color: "#e5e6f8"
            text: root.cursor < 0 ? qsTr("Последние 3 минуты")
                : qsTr("%1 с назад").arg(Math.round((1 - root.cursor) * root.windowMs / 1000))
            Layout.fillWidth: true
        }
        Label { text: qsTr("Приём"); color: root.receive }
        Label { text: qsTr("Ваш экран"); color: root.send }
    }

    component Plot: RowLayout {
        id: plot
        required property string title
        required property string field
        required property int minimum
        property string sent
        property int decimals: 0
        readonly property real peak: {
            let high = -1
            for (const p of root.samples)
                if (p.time >= root.now - root.windowMs)
                    high = Math.max(high, p[field], p[sent] ?? -1)
            return high
        }
        readonly property int scaleMax: Math.max(minimum, Math.ceil(peak))
        Layout.fillHeight: true
        Layout.fillWidth: true

        function value(key) {
            const reading = root.point?.[key] ?? -1
            return reading < 0 ? "-" : reading.toFixed(decimals)
        }

        Column {
            Layout.preferredWidth: root.captionWidth
            Label { text: plot.title; font.pixelSize: 13; color: "#bfc1d8" }
            Row {
                spacing: Theme.spacingM
                Label { text: plot.value(plot.field); color: root.receive; font.weight: Font.DemiBold }
                Label { visible: !!plot.sent; text: plot.value(plot.sent); color: root.send; font.weight: Font.DemiBold }
            }
        }
        Rectangle {
            color: "#212127"
            radius: 5
            Layout.fillWidth: true
            Layout.fillHeight: true
            Canvas {
                id: trace
                readonly property double end: root.now
                objectName: "trace-" + plot.field
                anchors.fill: parent
                onEndChanged: requestPaint()
                onPaint: {
                    const c = getContext("2d")
                    c.clearRect(0, 0, width, height)
                    c.fillStyle = "#41414a"
                    for (let i = 1; i < 3; ++i)
                        c.fillRect(Math.round(i * width / 3), 0, 1, height)
                    c.fillRect(0, height - 3, width, 1)
                    c.lineWidth = 2
                    c.lineJoin = "round"
                    for (const key of [plot.field, plot.sent]) {
                        if (!key)
                            continue
                        c.strokeStyle = c.fillStyle = key === plot.field ? root.receive : root.send
                        c.beginPath()
                        let connected = false
                        for (const p of root.samples) {
                            if (p[key] < 0 || p.time < end - root.windowMs) {
                                connected = false
                                continue
                            }
                            const x = width * (1 - (end - p.time) / root.windowMs)
                            const y = height - 3 - (height - 6) * p[key] / plot.scaleMax
                            if (connected && !p.gap)
                                c.lineTo(x, y)
                            else {
                                c.moveTo(x, y)
                                c.fillRect(x - 1.5, y - 1.5, 3, 3)
                            }
                            connected = true
                        }
                        c.stroke()
                    }
                }
                HoverHandler {
                    onPointChanged: if (hovered) root.cursor = point.position.x / trace.width
                    onHoveredChanged: if (!hovered) root.cursor = -1
                }
            }
            Rectangle {
                visible: root.cursor >= 0
                x: root.cursor * parent.width
                width: 1
                height: parent.height
                color: "#dfdff8"
            }
            Label {
                anchors.centerIn: parent
                visible: plot.peak < 0
                color: "#bfc1d8"
                font.pixelSize: 12
                text: qsTr("Нет данных")
            }
        }
        Label {
            text: plot.peak < 0 ? "" : String(plot.scaleMax)
            font.pixelSize: 12
            color: "#bfc1d8"
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 42
        }
    }

    Plot { title: qsTr("RTT до моста, мс"); field: "rtt"; minimum: 100 }
    Plot { title: qsTr("Джиттер, мс"); field: "jitter"; minimum: 30 }
    Plot { title: qsTr("Потери, %"); field: "rxLoss"; sent: "txLoss"; minimum: 5; decimals: 1 }
    Plot { title: qsTr("Битрейт, кбит/с"); field: "rxKbps"; sent: "txKbps"; minimum: 100 }
    Item {
        id: axis
        implicitHeight: 16
        Layout.leftMargin: root.captionWidth + 5
        Layout.rightMargin: 47
        Layout.fillWidth: true
        Repeater {
            model: [qsTr("-3 мин"), qsTr("-2 мин"), qsTr("-1 мин"), qsTr("Сейчас")]
            delegate: Label {
                required property int index
                required property string modelData
                x: Math.max(0, Math.min(axis.width - width, index * axis.width / 3 - width / 2))
                text: modelData
                font.pixelSize: 12
                color: "#bfc1d8"
            }
        }
    }
}
