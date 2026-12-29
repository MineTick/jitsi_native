pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../qml/components"

Item {
    id: root
    width: 240
    height: 100

    Component {
        id: controls
        DeviceControls {
            session: QtObject {
                property bool mic
                property bool camera
                property int warnings
                function devices(audio, video) { mic = audio; camera = video }
                function warning(message) { ++warnings }
            }
            property QtObject access: QtObject {
                property int status: Qt.PermissionStatus.Undetermined
                property int requests
                function request() { ++requests }
            }
        }
    }

    TestCase {
        name: "DevicePermissions"
        when: windowShown

        function test_deniedCamera() {
            const view = createTemporaryObject(controls, root)
            verify(!!view, "Component exists")
            const camera = findChild(view, "toggleCamera")
            verify(!!camera, "Object exists")
            camera.permission = view.access
            mouseClick(camera)
            tryCompare(view.access, "requests", 1)
            tryCompare(view.session, "camera", false)
            view.access.status = Qt.PermissionStatus.Denied
            tryCompare(view.session, "warnings", 1)
            tryCompare(view.session, "camera", false)
        }

        function test_micAfterGrant() {
            const view = createTemporaryObject(controls, root)
            verify(!!view, "Component exists")
            const mic = findChild(view, "toggleMic")
            verify(!!mic, "Object exists")
            mic.permission = view.access
            mouseClick(mic)
            tryCompare(view.access, "requests", 1)
            tryCompare(view.session, "mic", false)
            view.access.status = Qt.PermissionStatus.Granted
            tryCompare(view.session, "mic", true)
            mouseClick(mic)
            tryCompare(view.session, "mic", false)
            tryCompare(view.access, "requests", 1)
        }
    }
}
