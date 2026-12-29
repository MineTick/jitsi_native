import QtQuick
import QtTest
import "../qml"

TestCase {
    id: root
    name: "Session"

    QtObject {
        id: stub
        signal update(string kind, string data)
        function join(link, name, password, credentials, mic, camera) {
            update("joined", "demo")
        }
        function devices(mic, camera) {
            update("devices", JSON.stringify([mic, camera]))
        }
    }

    Session {
        id: room
        backend: stub
    }

    function test_independentCameraAndScreen() {
        room.join("https://meet.example/demo", "Аня", "")
        verify(room.joined)
        room.devices(true, true)
        stub.update("share", "ready")
        compare(room.tiles.count, 1)
        stub.update("share", "on")
        compare(room.tiles.count, 2)
        verify(room.tiles.get(0).camera)
        verify(room.tiles.get(1).screen)
        room.devices(true, false)
        verify(!room.camera)
        compare(room.sharing, "on")
        compare(room.find("desktop"), 1)
        room.devices(false, true)
        stub.update("share", "off")
        compare(room.tiles.count, 1)
        verify(room.camera)
        verify(!room.mic)
        stub.update("end", "")
        compare(room.tiles.count, 0)
        verify(!room.camera)
        verify(!room.busy)
    }
}
