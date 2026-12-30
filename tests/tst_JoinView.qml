pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../qml"

Item {
    id: root
    width: 1080
    height: 660

    Component {
        id: lobby
        JoinView {
            width: root.width
            height: root.height
            session: Session {
                backend: QtObject { signal update(string kind, string data) }
                status: qsTr("Подключение к серверу\nПовторная попытка")
            }
        }
    }

    TestCase {
        name: "JoinView"
        when: windowShown

        function test_version() {
            const previous = Qt.application.version
            try {
                Qt.application.version = "0.1.0-dev.123"
                const view = createTemporaryObject(lobby, root, {width: 600, height: 441})
                verify(!!view, "Component exists")
                const version = findChild(view, "appVersion")
                verify(!!version, "Object exists")
                const actions = findChild(view, "joinActions")
                verify(!!actions, "Object exists")
                tryCompare(view, "entrance", 1)
                compare(version.text, "v0.1.0-dev.123")
                verify(version.mapToItem(actions, version.width, 0).x < 0)
            } finally {
                Qt.application.version = previous
            }
        }

        function test_resize() {
            const view = createTemporaryObject(lobby, root)
            verify(!!view, "Component exists")
            const actions = findChild(view, "joinActions")
            verify(!!actions, "Object exists")
            const title = findChild(view, "joinTitle")
            verify(!!title, "Object exists")
            const status = findChild(view, "joinStatus")
            verify(!!status, "Object exists")
            for (const [w, h] of [[862, 441], [760, 540], [1080, 660]]) {
                view.width = w
                view.height = h
                waitForRendering(view)
                verify(actions.mapToItem(title, 0, actions.height).y < 0)
                compare(status.mapToItem(view, 0, status.height).y <= h, true)
            }
        }
    }
}
