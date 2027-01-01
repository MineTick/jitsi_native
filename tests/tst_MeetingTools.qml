pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../qml"
import "../qml/components"

Item {
    id: root
    width: 760
    height: 540

    QtObject {
        id: stub
        signal update(string kind, string data)
        function stats() {}
        function join() { update("joined", "private-room") }
    }
    Session { id: room; backend: stub }
    Component {
        id: control
        MeetingTools { session: room; width: 44; height: 44 }
    }

    TestCase {
        property var tools
        name: "MeetingTools"
        when: windowShown

        function init() {
            room.join("https://meet.example/private-room?jwt=secret", "Me", "")
            room.participant({key: "peer:alice", name: "Alice", mic: true, camera: true})
            tools = createTemporaryObject(control, root)
            verify(!!tools, "Component exists")
        }

        function cleanup() {
            stub.update("end", "")
        }

        function test_metricsAndPrivateLog() {
            const now = Date.now()
            const audio = {key: "peer:alice", kind: "audio", ssrc: 8675309,
                packets: 70, lost: 1, bytes: 3900, jitter: 45}
            const camera = {key: audio.key, kind: "camera", ssrc: 3,
                packets: 500, lost: 0, bytes: 7000, jitter: 7}
            const report = {streams: [audio, camera]}
            tools.updateStats(report, now)
            verify(room.diagnosticText().includes("rxKbps=-"))
            verify(!room.diagnosticText().includes("issue="))
            report.rtt = 250
            report.send = {kbps: 0, loss: 3, fps: 0}
            audio.bytes += 12000
            camera.bytes += 50000
            audio.packets += 97
            audio.lost += 3
            camera.packets += 500
            tools.updateStats(report, now + 2000)
            const point = tools.history[1]
            compare(point.rtt, 250)
            compare(point.rxLoss, 3)
            compare(point.jitter, 45)
            compare(point.rxKbps, 248)
            compare(point.txKbps, 0)
            compare(point.txLoss, 3)
            const log = room.diagnosticText()
            verify(log.includes("rxKbps=248"))
            verify(log.includes("issue=rtt,rx-loss,jitter,tx-loss"))
            for (const secret of ["Alice", "peer:alice", "8675309", "secret", "private-room", "undefined"])
                verify(!log.includes(secret))
            stub.update("end", "")
            compare(tools.history.length, 0)
            verify(room.diagnosticText().includes("issue="))
            room.join("https://meet.example/new", "Me", "")
            verify(!room.diagnosticText().includes("issue="))
        }

        function test_historySkipsGapsAndResets() {
            const now = Date.now()
            const audio = {key: "peer:alice", kind: "audio", ssrc: 1, packets: 70, lost: 1, bytes: 4000}
            const report = {streams: [audio], rtt: 0}
            tools.updateStats(report, now)
            audio.packets++
            tools.updateStats(report, now + 3000)
            compare(tools.history[1].rxKbps, 0)
            compare(tools.history[1].rxLoss, 0)
            compare(tools.history[1].jitter, -1)
            compare(tools.history[1].rtt, 0)
            compare(tools.history[1].txKbps, -1)
            stub.update("media-reset", "ice=Auto cause=ice-failed")
            tools.updateStats(report, now + 4000)
            compare(tools.history[2].rxKbps, -1)
            verify(tools.history[2].gap)
            tools.updateStats(report, now + 24000)
            verify(tools.history[3].gap)
            verify(room.diagnosticText().includes("issue=stats-gap"))
            tools.updateStats(report, now + 195000)
            compare(tools.history.length, 2)
        }

        function test_graphTab() {
            const now = Date.now()
            tools.updateStats({streams: [], rtt: 80}, now - 90000)
            tools.updateStats({streams: [], rtt: 42}, now)
            tools.click()
            const panel = findChild(tools, "statisticsPanel")
            verify(!!panel, "Statistics dialog")
            if (!Theme.reducedMotion)
                compare(panel.y, panel.parent.height)
            const show = findChild(tools, "showGraphs")
            verify(!!show, "Object exists")
            show.click()
            tryVerify(() => !!findChild(tools, "networkHistory"))
            const charts = findChild(tools, "networkHistory")
            verify(!!charts, "Object exists")
            compare(charts.samples.length, 2)
            tryCompare(panel, "opened", true)
            verify(panel.width <= root.width && panel.height <= root.height)
            fuzzyCompare(panel.y, (panel.parent.height - panel.height) / 2, 1)
            const trace = findChild(charts, "trace-rtt")
            verify(!!trace, "RTT history")
            mouseMove(trace, -10, trace.height / 2)
            compare(charts.point.rtt, 42)
            mouseMove(trace, trace.width / 2, trace.height / 2)
            tryVerify(() => charts.point?.rtt === 80)
            mouseMove(trace, trace.width / 3, trace.height / 2)
            tryCompare(charts, "point", null)
            mouseMove(trace, -10, trace.height / 2)
            tryVerify(() => charts.point?.rtt === 42)
            const stats = findChild(tools, "showStreams")
            verify(!!stats, "Object exists")
            stats.click()
            tryVerify(() => !findChild(tools, "networkHistory"))
        }
    }
}
