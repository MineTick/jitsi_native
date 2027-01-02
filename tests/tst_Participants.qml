pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../qml"
import "../qml/components"

Item {
    id: root
    width: 900
    height: 600

    QtObject {
        id: stub
        property string action
        property var lastMix
        property var video
        property var point
        property double saved
        function mix(key, gain, solo) { lastMix = [key, gain, solo] }
        function receive_video(key, height, priority) { video = [key, height, priority] }
        function mark(key, x, y, pin) { point = [key, x, y, pin] }
        function stats() {}
        function snapshot(id) { saved = id }
        signal update(string kind, string data)
        function join() { update("joined", "demo") }
        function moderate(type, key) { action = type + "/" + key }
        function raise_hand(raised) { update("hand", String(raised)) }
    }
    Session { id: room; backend: stub }
    Component { id: meeting; Meeting { width: 900; height: 600; session: room } }
    Component {
        id: panel
        MemberDialog { session: room; memberKey: "peer:a"; pinned: false }
    }
    Component {
        id: overlay
        ScreenMarks { session: room; streamKey: "peer:a/v1"; width: 400; height: 200 }
    }
    TestCase {
        name: "Participants"
        when: windowShown

        function init() {
            stub.action = ""
            room.join("https://meet.example/demo", "Серпенс", "")
            room.participant({key: "peer:a", name: "Анна", mic: true, camera: false, hand: true})
        }

        function cleanup() {
            stub.update("end", "")
        }

        function test_volumeBoost() {
            const dialog = createTemporaryObject(panel, root)
            const slider = findChild(dialog, "volume")
            compare(slider.to, 300)
            tryCompare(dialog, "opened", true)
            const y = slider.height / 2
            mousePress(slider, 1, y)
            compare(stub.lastMix, ["peer:a", 0, false])
            tryCompare(slider.handle, "scale", 1.5)
            mouseMove(slider, slider.width - 1, y)
            compare(stub.lastMix, ["peer:a", 300, false])
            mouseRelease(slider, slider.width - 1, y)
            tryCompare(slider.handle, "scale", 1)
            findChild(dialog, "solo").click()
            compare(stub.lastMix, ["peer:a", 300, true])
            room.mix("peer:a", 301, true)
            compare(dialog.person.gain, 300)
            findChild(dialog, "resetVolume").click()
            compare(slider.value, 100)
            compare(stub.lastMix, ["peer:a", 100, true])
            slider.forceActiveFocus()
            keyClick(Qt.Key_Right)
            compare(stub.lastMix, ["peer:a", 101, true])
        }

        function test_mixAndAlias() {
            room.participant({key: "peer:b", name: "Анна", mic: true, camera: false})
            const dialog = createTemporaryObject(panel, root)
            const slider = findChild(dialog, "volume")
            compare(slider.value, 100)
            slider.value = 42
            slider.moved()
            compare(stub.lastMix, ["peer:a", 42, false])
            findChild(dialog, "solo").click()
            compare(stub.lastMix, ["peer:a", 42, true])
            compare(room.soloCount, 1)
            const alias = findChild(dialog, "alias")
            alias.text = " Аня "
            alias.accepted()
            room.participant({key: "peer:a", name: "Анна", mic: false, camera: false})
            compare(dialog.displayTitle, "Аня")
            compare(room.displayName("peer:a/v1", "Анна"), "Аня")
            compare(room.tiles.get(1).gain, 42)
            compare(room.tiles.get(2).gain, 100)
            verify(!room.tiles.get(2).solo)
            room.remove("peer:a")
            compare(room.soloCount, 0)
            compare(room.displayName("peer:a", "Анна"), "Анна")
        }

        function test_receiveAndSave() {
            const dialog = createTemporaryObject(panel, root)
            const picker = findChild(dialog, "streamQuality")
            findChild(dialog, "priority").click()
            compare(stub.video, ["peer:a", -1, true])
            picker.activated(1)
            compare(stub.video, ["peer:a", 0, false])
            room.frame("peer:a", 135)
            compare(dialog.person.frame, "")
            picker.activated(3)
            compare(stub.video, ["peer:a", 360, false])
            room.frame("peer:a", 4294967294)
            findChild(dialog, "snapshot").click()
            compare(stub.saved, 4294967294)
        }

        function test_pointer() {
            const layer = createTemporaryObject(overlay, root)
            mouseClick(layer, 100, 150)
            compare(stub.point, ["peer:a/v1", 0.25, 0.75, true])
            compare(layer.count, 1)
            stub.update("mark", '["peer:b/v0","peer:a",0,1,true]')
            compare(layer.count, 1)
            for (let i = 0; i < 10; ++i)
                room.mark("peer:a/v1", "peer:a", i / 10, 0.1, false)
            compare(layer.count, 2)
        }

        function test_meetingTools() {
            const view = createTemporaryObject(meeting, root)
            const tools = findChild(view, "meetingTools")
            tools.click()
            const start = findChild(tools, "toggleTimer")
            start.click()
            compare(tools.countdown, "30:00")
            tools.tick(tools.deadline)
            compare(tools.seconds, 0)
            stub.update("peer-rtt", '["peer:a",76]')
            const now = Date.now()
            const stream = {ssrc: 100, key: "peer:a", kind: "audio", bytes: 900, packets: 99, lost: 1, jitter: 12}
            tools.updateStats({streams: [stream]}, now)
            stream.bytes += 12000
            tools.updateStats({streams: [stream], rtt: 5}, now + 1000)
            compare(tools.streams[0].rate, "96 кбит/с")
            compare(tools.streams[0].lost, "1.0%")
            compare(tools.streams[0].latency, "76 мс")
            compare(tools.streams[0].jitter, "12 мс")
            compare(tools.rtt, "5 мс")
            tools.updateStats({streams: [], send: {codec:"VP8", height:900, fps:24, kbps:1650, target:1850, encodeMs:7, loss:1.5}}, now + 2000)
            verify(tools.outgoing.includes("900p"))
            verify(tools.outgoing.includes("1650"))
            verify(tools.outgoing.includes("1.5%"))
            tools.updateStats({streams: []}, now + 3000)
            compare(tools.outgoing, "")
        }

        function test_rosterAndHands() {
            const view = createTemporaryObject(meeting, root)
            stub.update("share", "on")
            compare(room.people, 2)
            findChild(view, "people").click()
            tryCompare(view, "chatProgress", 1)
            verify(!findChild(view, "muteAll").visible)
            stub.update("moderator", "true")
            verify(findChild(view, "muteAll").visible)
            verify(room.tiles.get(0).moderator)
            findChild(view, "hand").click()
            verify(room.tiles.get(0).hand)
            findChild(view, "muteAll").click()
            compare(stub.action, "")
            findChild(view, "confirm").click()
            compare(stub.action, "mute-all/")
            view.chatOpen = true
            verify(!view.peopleOpen)
        }

        function test_confirmAndRevoke() {
            stub.update("moderator", "true")
            const dialog = createTemporaryObject(panel, root)
            findChild(dialog, "kick").click()
            compare(stub.action, "")
            stub.update("moderator", "false")
            dialog.apply("kick")
            compare(stub.action, "")
        }

        function test_promoteAndLeave() {
            stub.update("moderator", "true")
            const dialog = createTemporaryObject(panel, root)
            findChild(dialog, "promote").click()
            compare(stub.action, "")
            findChild(dialog, "confirm").click()
            compare(stub.action, "promote/peer:a")
            verify(!room.tiles.get(1).moderator)
            room.remove("peer:a")
            verify(!dialog.allowed)
        }
    }
}
