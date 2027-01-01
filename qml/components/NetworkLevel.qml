pragma ComponentBehavior: Bound
import QtQuick

Rectangle {
    id: root
    required property bool local
    property int rtt: -1
    property int jitter: -1
    property real loss: -1
    readonly property int level: loss >= 8 || jitter >= 80 || rtt >= 400 ? 1
        : loss >= 3 || jitter >= 45 || rtt >= 250 ? 2
        : loss >= 1 || jitter >= 25 || rtt >= 150 ? 3
        : loss >= 0 || jitter >= 0 || rtt >= 0 ? 4 : 0
    readonly property string detail: {
        if (!level)
            return qsTr("Нет свежих данных о связи")
        const lines = [qsTr("Связь · %1 из 4").arg(level)]
        if (rtt >= 0)
            lines.push(qsTr("RTT до моста · %1 мс").arg(rtt))
        if (loss >= 0)
            lines.push((local ? qsTr("Потери при показе экрана · %1%") : qsTr("Потери при приёме · %1%")).arg(loss.toFixed(1)))
        if (jitter >= 0)
            lines.push(qsTr("Джиттер · %1 мс").arg(jitter))
        return lines.join("\n")
    }
    property real strength: level
    property color accent: level === 1 ? "#ff777c" : level === 2 ? "#ffc766" : "#62e2af"
    Behavior on strength { Tween { duration: Theme.durationReveal } }
    Behavior on accent { Tween { duration: Theme.durationPalette } }
    width: 36
    height: 30
    radius: 7
    color: "#bc080811"
    scale: hover.hovered ? 1.08 : 1
    Behavior on scale { Theme.QuickFeedback {} }
    HoverHandler { id: hover }
    AnimatedToolTip {
        visible: root.visible && hover.hovered
        font.pixelSize: 13
        x: root.width - width
        text: root.detail
    }

    Row {
        id: bars
        anchors.centerIn: parent
        height: 17
        spacing: 2
        Repeater {
            model: 4
            Rectangle {
                required property int index
                readonly property real fill: Math.min(1, Math.max(0, root.strength - index))
                anchors.bottom: bars.bottom
                width: 3
                height: 5 + 4 * index
                radius: 1.5
                color: "#636572"
                Rectangle {
                    anchors.bottom: parent.bottom
                    width: parent.width
                    height: parent.height * parent.fill
                    radius: parent.radius
                    color: root.accent
                }
            }
        }
    }
}
