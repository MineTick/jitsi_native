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
            id: joinView
            width: root.width
            height: root.height
            session: Session {
                property string requestedLog
                parent: joinView
                backend: QtObject {
                    property string copied
                    signal update(string kind, string data)
                    function join() {}
                    function copy_diagnostics(text) { copied = text }
                }
                status: qsTr("Подключение к серверу\nПовторная попытка")
                onSaveDiagnosticsRequested: (file, snapshot) => requestedLog = snapshot
            }
        }
    }

    TestCase {
        name: "JoinView"
        when: windowShown

        function test_diagnosticsAfterFailedJoin() {
            const view = createTemporaryObject(lobby, root)
            const room = view.session
            const copy = findChild(view, "copyLastDiagnostics")
            const save = findChild(view, "saveLastDiagnostics")
            room.join("https://meet.example/demo?jwt=private", "Иван", "secret")
            room.backend.update("status", "Подключение к XMPP...")
            tryVerify(() => copy.visible && copy.enabled && save.visible && save.enabled)
            room.backend.update("end", "Ошибка private")
            tryCompare(view, "entrance", 1)
            verify(copy.visible && copy.enabled && save.visible && save.enabled)
            copy.click()
            const log = room.backend.copied
            verify(log.includes("Загрузка настроек") && log.includes("Подключение к XMPP"))
            verify(log.includes("join-failed"))
            verify(!/Иван|secret|demo|private|meet\.example/.test(log))
            compare(room.requestedLog, "")
            save.click()
            compare(room.requestedLog, log)
            room.join("https://meet.example/other", "Иван", "")
            room.backend.update("status", "Вход в комнату...")
            room.backend.update("joined", "other")
            verify(room.diagnosticText().includes("Вход в комнату"))
            verify(!room.diagnosticText().includes("join-failed"))
        }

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
                mouseClick(version)
                tryCompare(view.updates, "opened", true)
                verify(!view.updates.supported)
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
