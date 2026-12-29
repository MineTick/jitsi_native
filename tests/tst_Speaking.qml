pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../qml"

Item {
    id: root
    width: 900
    height: 600

    QtObject {
        id: stub
        signal update(string kind, string data)
        function stats() {}
        function join() { update("joined", "voice") }
        function devices() {}
        function voice(key, level) { update("voice", JSON.stringify([key, level])) }
    }
    Session { id: room; backend: stub }
    Component { id: call; Meeting { anchors.fill: parent; session: room } }

    TestCase {
        name: "Speaking"
        when: windowShown

        function init() {
            room.join("https://meet.example/voice", "Серпенс", "")
            room.participant({key: "peer:a", name: "Ира", mic: false, camera: false})
        }

        function cleanup() {
            stub.update("end", "")
        }

        function test_mutedAtEntry() {
            const view = createTemporaryObject(call, root)
            waitForRendering(view)
            const tile = findChild(view, "tile-peer:a")
            verify(!!tile && tile.muted)
            stub.voice("peer:a", 70)
            compare(tile.level, 0)
            room.participant({key: "peer:a", name: "Ира", mic: true, camera: false})
            tryVerify(() => tile.muteProgress === 0)
            const caption = findChild(tile, "tileCaption")
            const restingX = caption.x
            stub.voice("peer:a", 70)
            compare(tile.level, 70)
            tryCompare(tile, "voiceProgress", 1)
            compare(caption.x, restingX)
            tryVerify(() => !!findChild(tile, "speakerOutline"))
            room.participant({key: "peer:a", name: "Ира", mic: false, camera: false})
            compare(tile.level, 0)
            verify(tile.muted)
            tryVerify(() => caption.x > restingX)
        }

        function test_colorsFollowAvatars() {
            const view = createTemporaryObject(call, root)
            room.devices(true, false)
            room.participant({key: "peer:a", name: "Анна Воскресенская", mic: true, camera: false})
            waitForRendering(view)
            const local = findChild(view, "tile-local")
            const other = findChild(view, "tile-peer:a")
            stub.voice("local", 44)
            stub.voice("peer:a", 50)
            tryVerify(() => !!findChild(local, "speakerOutline") && !!findChild(other, "speakerOutline"))
            const hue = tile => findChild(tile, "speakerOutline").accent.hsvHue
            verify(Math.abs(hue(local) - Qt.color("#6a50d3").hsvHue) < 0.001)
            tryVerify(() => Math.abs(hue(other) - Qt.color("#4380e2").hsvHue) < 0.001)
            tryVerify(() => !findChild(local, "speakerOutline"), 1500)
        }

        function test_overlapAndSilence() {
            room.devices(true, false)
            room.participant({key: "peer:b", name: "Пётр", mic: true, camera: true})
            stub.update("share", "on")
            stub.voice("local", 48)
            stub.voice("peer:b", 86)
            stub.voice("desktop", 62)
            compare(room.tiles.get(0).level, 48)
            compare(room.tiles.get(2).level, 86)
            compare(room.tiles.get(3).level, 0)
            room.devices(false, false)
            compare(room.tiles.get(0).level, 0)
            room.remove("peer:a")
            tryVerify(() => room.tiles.get(1).level === 0, 1000)
            room.remove("peer:b")
            stub.voice("peer:b", 80)
            compare(room.people, 1)
        }
    }
}
