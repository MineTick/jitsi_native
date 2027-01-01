pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

ActionButton {
    id: root
    required property var session
    readonly property bool connected: session.joined && !session.reconnecting
    property double deadline: 0
    property int seconds: 0
    property var samples: ({})
    property var history: []
    readonly property int windowMs: 180000
    property bool graphs: false
    property double previousTime: 0
    property var streams: []
    property string rtt: "-"
    property string outgoing: ""
    property bool sendingRed: session.codec.red ?? false
    readonly property string countdown: Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0")
    objectName: "meetingTools"
    flat: !seconds
    text: seconds ? countdown : ""
    icon { source: "../icons/stats.svg"; color: "white"; width: 21; height: 21 }
    Accessible.name: qsTr("Статистика и таймер")
    ToolTip.visible: hovered
    ToolTip.text: Accessible.name
    onClicked: {
        panel.open()
        session.backend.stats()
    }

    function tick(now) {
        seconds = Math.max(0, Math.ceil((deadline - now) / 1000))
        if (deadline && !seconds) {
            deadline = 0
            session.notice(qsTr("Время встречи истекло"))
        }
    }

    Timer {
        running: root.deadline > 0
        repeat: true
        interval: 500
        onTriggered: root.tick(Date.now())
    }
    Timer {
        running: root.connected
        interval: panel.visible || ["on", "paused"].includes(root.session.sharing) ? 1000 : 3000
        repeat: true
        triggeredOnStart: true
        onTriggered: root.session.backend.stats()
    }

    function updateStats(report, now) {
        const elapsed = now - previousTime
        const current = {}
        const rows = []
        const reception = {}
        let receivedBytes = -1
        let loss = -1
        let lossDetail = ""
        const s = report.send
        if (session.tiles.count && session.tiles.get(0).key === "local") {
            if (report.rtt !== undefined)
                session.tiles.set(0, {rtt: report.rtt, rttTime: now})
            session.tiles.set(0, {loss: s?.loss ?? -1, jitter: -1, networkTime: now})
        }
        for (const stream of report.streams) {
            const index = session.find(stream.key)
            if (index < 0)
                continue
            const peer = session.tiles.get(index)
            const prev = samples[stream.ssrc]
            current[stream.ssrc] = {key: stream.key, bytes: stream.bytes, packets: stream.packets, lost: stream.lost}
            const recent = prev?.key === stream.key && elapsed > 0 && elapsed < 15000
                && stream.packets >= prev.packets
            const bytes = recent && stream.bytes >= prev.bytes ? stream.bytes - prev.bytes : -1
            if (bytes >= 0)
                receivedBytes = Math.max(0, receivedBytes) + bytes
            if (recent) {
                const received = stream.packets - prev.packets
                const missing = stream.lost >= prev.lost ? stream.lost - prev.lost : -1
                if (received || missing > 0) {
                    // A healthy video stream should not mask gaps in speech
                    const sample = reception[index] ?? {loss: -1, jitter: -1, networkTime: now}
                    if (missing >= 0) {
                        const total = received + missing
                        const percent = 100 * missing / total
                        sample.loss = Math.max(sample.loss, percent)
                        if (percent > loss) {
                            loss = percent
                            lossDetail = missing > 0
                                ? " rxLost=" + (stream.kind ?? "-") + ":" + missing + "/" + total : ""
                        }
                    }
                    sample.jitter = Math.max(sample.jitter, stream.jitter ?? -1)
                    reception[index] = sample
                }
            }
            if (!panel.visible)
                continue
            const total = stream.packets + stream.lost
            const rate = bytes >= 0 ? Math.round(bytes * 8 / elapsed) + qsTr(" кбит/с") : "-"
            const lost = total > 0 ? (stream.lost * 100 / total).toFixed(1) + "%" : "-"
            const jitter = stream.jitter === undefined ? "-" : stream.jitter + qsTr(" мс")
            const latency = now - peer.rttTime < 15000 ? peer.rtt + qsTr(" мс") : "-"
            const kind = stream.kind === "audio" ? qsTr("Звук") : stream.kind === "screen" ? qsTr("Экран") : qsTr("Камера")
            rows.push({title: session.displayName(peer.key, peer.name), kind, rate, lost, jitter, latency})
        }
        let jitter = -1
        for (const index in reception) {
            const sample = reception[index]
            session.tiles.set(Number(index), sample)
            jitter = Math.max(jitter, sample.jitter)
        }
        // Keep only aggregate measurements, never peer rows or keys
        const rxKbps = receivedBytes < 0 ? -1 : Math.round(receivedBytes * 8 / elapsed)
        const gap = previousTime === 0 || elapsed > 5000 || elapsed <= 0
        history = history.filter(p => p.time >= now - windowMs && p.time < now).slice(-359).concat({
            time: now, gap, rtt: report.rtt ?? -1, jitter, rxLoss: loss, rxKbps,
            txLoss: s?.loss ?? -1, txKbps: s?.kbps ?? -1
        })
        const issues = []
        if (previousTime && elapsed > 5000)
            issues.push("stats-gap")
        if (report.rtt >= 250)
            issues.push("rtt")
        if (loss >= 3)
            issues.push("rx-loss")
        if (jitter >= 45)
            issues.push("jitter")
        if (s?.loss >= 3)
            issues.push("tx-loss")
        let line = "ice=" + (report.ice ?? "-") + " rttMs=" + (report.rtt ?? "-")
            + " rxLoss%=" + (loss < 0 ? "-" : loss.toFixed(1)) + lossDetail
            + " jitterMs=" + (jitter < 0 ? "-" : jitter) + " rxKbps=" + (rxKbps < 0 ? "-" : rxKbps)
            + " intervalMs=" + (previousTime && elapsed > 0 ? elapsed : "-")
        if (s) {
            line += " screen=" + (s.codec ?? "-") + " " + (s.height ?? "-") + "p fps=" + (s.fps ?? "-")
                + " kbps=" + (s.kbps ?? "-") + " target=" + (s.target ?? "-") + " peakKB=" + (s.peakKB ?? "-")
                + " encodeMs=" + (s.encodeMs ?? "-") + " txLoss%=" + (s.loss?.toFixed(1) ?? "-")
                + " lossAgeS=" + (s.lossAge ?? "-") + " uplink%=" + (s.uplink ?? "-") + " viewers%=" + (s.viewers ?? "-")
        }
        if (issues.length)
            line += " issue=" + issues.join(",")
        session.recordDiagnostic(now, line)
        samples = current
        previousTime = now
        if (!panel.visible)
            return
        streams = rows
        rtt = report.rtt === undefined ? "-" : report.rtt + qsTr(" мс")
        sendingRed = report.red ?? session.codec.red ?? false
        outgoing = s ? qsTr("Ваш экран · %1 · %2p · %3 кадр/с · %4 кбит/с (цель %5)")
            .arg(s.codec ?? "-").arg(s.height ?? "-").arg(s.fps ?? "-").arg(s.kbps ?? "-").arg(s.target ?? "-")
            + "\n" + qsTr("Кодирование %1 мс · Потери до моста %2")
            .arg(s.encodeMs ?? "-").arg(s.loss === undefined ? "-" : s.loss.toFixed(1) + "%") : ""
    }

    function clearPanel() {
        streams = []
        rtt = "-"
        outgoing = ""
    }

    Connections {
        target: root.session
        function onStatistics(report) {
            if (root.connected)
                root.updateStats(report, Date.now())
        }
        function onMediaReset() {
            root.samples = ({})
            root.previousTime = 0
            root.clearPanel()
        }
        function onJoinedChanged() {
            if (!root.session.joined) {
                shareRtt.checked = false
                root.history = []
                root.graphs = false
            }
        }
    }

    PanelDialog {
        id: confirmRejoin
        objectName: "confirmRejoin"
        width: Math.min(440, parent.width - 32)
        padding: 22
        contentItem: ColumnLayout {
            spacing: 16
            Label {
                text: qsTr("Перезайти по ссылке?")
                color: "white"
                font.pixelSize: 20
                font.weight: Font.DemiBold
            }
            Label {
                text: qsTr("Вы выйдете из текущей встречи. Сервер может открыть другую встречу по той же ссылке. Показ экрана остановится.")
                color: "#c2c2c2"
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                ActionButton { text: qsTr("Отмена"); flat: true; onClicked: confirmRejoin.reject() }
                ActionButton {
                    objectName: "acceptRejoin"
                    text: qsTr("Перезайти")
                    enabled: root.connected
                    onClicked: confirmRejoin.accept()
                }
            }
        }
        onAccepted: {
            if (root.connected) {
                root.session.recordDiagnostic(Date.now(), "manual-rejoin")
                root.session.backend.rejoin()
            }
        }
    }

    PanelDialog {
        id: panel
        objectName: "statisticsPanel"
        width: Math.min(646, parent.width - 32)
        padding: parent.width < 532 ? 12 : 22
        onClosed: root.clearPanel()
        contentItem: ColumnLayout {
            spacing: panel.parent.height < 500 ? 8 : 12
            RowLayout {
                ActionButton {
                    objectName: "showStreams"
                    text: qsTr("Статистика")
                    horizontalPadding: 10
                    flat: root.graphs
                    onClicked: root.graphs = false
                }
                ActionButton {
                    objectName: "showGraphs"
                    text: qsTr("Графики")
                    horizontalPadding: 10
                    flat: !root.graphs
                    onClicked: root.graphs = true
                }
                Item { Layout.fillWidth: true }
                component LogButton: ActionButton {
                    flat: true
                    enabled: root.session.diagnostics.length > 0
                    display: panel.parent.width < 662 ? AbstractButton.IconOnly : AbstractButton.TextBesideIcon
                    ToolTip.visible: display === AbstractButton.IconOnly && hovered
                    ToolTip.text: text
                }
                LogButton {
                    objectName: "copyDiagnostics"
                    text: qsTr("Скопировать лог")
                    icon { source: "../icons/copy.svg"; color: "white"; width: 17; height: 17 }
                    onClicked: root.session.copyDiagnostics()
                }
                LogButton {
                    objectName: "saveDiagnostics"
                    text: qsTr("Сохранить лог")
                    icon { source: "../icons/save.svg"; color: "white"; width: 17; height: 17 }
                    onClicked: root.session.saveDiagnostics()
                }
                IconButton { iconName: "close"; text: qsTr("Закрыть"); onClicked: panel.close() }
            }
            Label {
                readonly property var cfg: root.session.codec
                text: qsTr("Ваш RTT до моста · %1").arg(root.rtt)
                    + (root.session.meetingCode ? qsTr("   Код встречи · %1").arg(root.session.meetingCode) : "")
                    + (cfg.bitrate ? "   Opus " + cfg.bitrate / 1000 + qsTr(" кбит/с") +
                        (cfg.stereo ? qsTr(" · стерео") : qsTr(" · моно")) + (cfg.red ? (root.sendingRed ? " · RED" : qsTr(" · RED в резерве")) : "") : "")
                color: "#99bbf3"
                font.pixelSize: 14
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            RowLayout {
                Layout.fillWidth: true
                AnimatedSwitch {
                    id: shareRtt
                    objectName: "shareRtt"
                    text: qsTr("Показывать мою задержку участникам этой встречи")
                    enabled: root.session.joined
                    onToggled: root.session.backend.share_rtt(checked)
                    Layout.fillWidth: true
                }
                ActionButton {
                    objectName: "rejoinMeeting"
                    text: qsTr("Перезайти")
                    flat: true
                    enabled: root.connected
                    onClicked: {
                        panel.close()
                        confirmRejoin.open()
                    }
                }
            }
            Label {
                text: root.outgoing
                visible: !root.graphs && text.length > 0
                textFormat: Text.PlainText
                color: "#b1e3cc"
                font.pixelSize: 14
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            component Line: RowLayout {
                id: line
                required property var dataRow
                property color tint: "#eeeeee"
                spacing: 6
                Repeater {
                    model: [line.dataRow.title, line.dataRow.kind, line.dataRow.rate,
                            line.dataRow.lost, line.dataRow.jitter, line.dataRow.latency]
                    delegate: Label {
                        required property string modelData
                        required property int index
                        text: modelData
                        textFormat: Text.PlainText
                        font.pixelSize: 14
                        color: line.tint
                        elide: Text.ElideRight
                        horizontalAlignment: index > 1 ? Text.AlignRight : Text.AlignLeft
                        Layout.fillWidth: index === 0 || panel.parent.width < 662
                        Layout.preferredWidth: index === 2 ? 110 : index ? 74 : 100
                    }
                }
            }
            Line {
                visible: !root.graphs
                tint: "#bfc1d8"
                dataRow: ({title: qsTr("Участник"), kind: qsTr("Поток"), rate: qsTr("Приём"),
                           lost: qsTr("Потери"), jitter: qsTr("Джиттер"), latency: "RTT"})
                Layout.fillWidth: true
            }
            ListView {
                id: table
                visible: !root.graphs
                clip: true
                model: root.streams.length
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(190, Math.max(70, panel.parent.height - (root.outgoing ? 385 : 330)))
                ScrollBar.vertical: ScrollBar {}
                delegate: Line {
                    required property int index
                    dataRow: root.streams[index] ?? ({})
                    height: 32
                    width: table.width
                }
                Label {
                    anchors.centerIn: parent
                    visible: !table.count
                    text: qsTr("Пока нет входящих потоков")
                    color: "#bfc1d8"
                }
            }
            Loader {
                active: root.graphs && panel.visible
                visible: active
                Layout.fillWidth: true
                Layout.preferredHeight: Math.max(200, Math.min(320, panel.parent.height - 300))
                sourceComponent: NetworkHistory {
                    objectName: "networkHistory"
                    samples: root.history
                    windowMs: root.windowMs
                    live: root.previousTime > 0
                }
            }
            Rectangle { implicitHeight: 1; color: "#3d3d3d"; Layout.fillWidth: true }
            RowLayout {
                Label {
                    text: qsTr("Мой таймер")
                    color: "white"
                    font.weight: Font.DemiBold
                    Layout.fillWidth: true
                }
                Label { visible: !!root.seconds; text: root.countdown; color: "#99bbf3" }
                SpinBox {
                    id: minutes
                    visible: !root.seconds
                    from: 1
                    to: 720
                    value: 30
                    editable: true
                    palette { base: "#292c44"; button: "#333651"; text: "white"; buttonText: "white"; dark: "#cccaff" }
                    Accessible.name: qsTr("Минуты")
                }
                Label { visible: minutes.visible; text: qsTr("мин"); color: "#bfc1d8" }
                ActionButton {
                    objectName: "toggleTimer"
                    text: root.seconds ? qsTr("Остановить") : qsTr("Запустить")
                    onClicked: {
                        const now = Date.now()
                        root.deadline = root.seconds ? 0 : now + minutes.value * 60000
                        root.tick(now)
                    }
                }
            }
        }
    }
}
