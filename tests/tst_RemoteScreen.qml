pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../qml"

TestCase {
    id: root
    name: "RemoteScreen"

    QtObject {
        id: stub
        signal update(string kind, string data)
        function join() { update("joined", "demo") }
        function screens(list) { update("screens", JSON.stringify(list)) }
    }

    Session { id: room; backend: stub }

    function test_joinWhileSharing() {
        room.join("https://meet.example/demo", "Аня", "")
        room.participant({key: "peer:a", name: "Аня", mic: false, camera: true})
        stub.update("share", "on")
        const key = "peer:a/v0"
        stub.screens([[key, "Аня"]])
        compare(room.tiles.count, 4)
        verify(room.tiles.get(3).screen)
        compare(room.tiles.get(3).frame, "")
        compare(room.people, 2)
        room.frame("peer:a", 44)
        room.frame(key, 17)
        stub.screens([[key, "Анна"]])
        compare(room.tiles.get(3).name, "Анна")
        verify(room.tiles.get(3).frame.startsWith("image://video/17/"))
        verify(room.tiles.get(1).frame.startsWith("image://video/44/"))
        stub.screens([])
        compare(room.find(key), -1)
        compare(room.tiles.count, 3)
        compare(room.find("desktop"), 2)
        stub.update("end", "")
    }
}
