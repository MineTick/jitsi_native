pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import QtCore
import "../qml/components"

TestCase {
    id: root
    readonly property url path: StandardPaths.writableLocation(StandardPaths.TempLocation)
        + "/jitsi-test-" + Date.now() + ".ini"
    property string selected
    property string warning
    name: "RoomsDialog"
    width: 760
    height: 540
    when: windowShown
    QtObject {
        id: stub
        function generate_name() { return "new-room" }
        function room_link(link, name) {
            if (name.includes(" "))
                return ""
            return name ? link + "/" + name : link.split("?")[0]
        }
    }
    Component {
        id: storage
        RoomBook { backend: stub; storage: root.path }
    }
    Component {
        id: panel
        RoomsDialog {
            readonly property RoomBook testBook: RoomBook { backend: stub; storage: root.path }
            session: ({book: testBook, warning: message => root.warning = message})
            currentLink: "https://meet.example/team/demo?jwt=private"
            onSelected: link => root.selected = link
        }
    }
    function test_slideFromBottom() {
        const dialog = createTemporaryObject(panel, root)
        const overlay = dialog.parent
        const height = Math.min(570, overlay.height - 32)
        function checkPosition() {
            const top = dialog.background.mapToItem(overlay, 0, 0)
            compare(dialog.opacity, 1)
            compare(dialog.scale, 1)
            compare(dialog.height, height)
            fuzzyCompare(top.x, (overlay.width - dialog.width) / 2, 1)
            fuzzyCompare(top.y, overlay.height - (overlay.height + height) * dialog.reveal / 2, 1)
        }
        checkPosition()
        tryVerify(() => dialog.reveal > 0)
        checkPosition()
        tryCompare(dialog, "opened", true)
        compare(dialog.reveal, 1)
        checkPosition()
        keyClick(Qt.Key_Escape)
        tryVerify(() => dialog.reveal < 1)
        if (dialog.visible)
            checkPosition()
        tryCompare(dialog, "visible", false)
        compare(dialog.reveal, 0)
    }

    function test_namesWhenReopening() {
        const office = "https://meet.example/office"
        const home = "https://meet.example/home"
        const other = "https://other.example/office"
        const first = createTemporaryObject(storage, root)
        first.setSaved(office, true)
        first.remember(office + "?jwt=secret", "Серпенс", "login")
        first.remember(other, "Аня", "")
        const next = createTemporaryObject(storage, root)
        compare(next.displayName(office), "Серпенс")
        compare(next.displayName(home), "Аня")
        compare(next.account(home), "login")
        compare(next.account(other), "")
        next.setSaved(office, false)
        compare(next.displayName(office), "Аня")
        next.setSaved(office, true)
        compare(next.displayName(office), "Аня")
        next.setSaved(office, false)
        next.remember(home, "", "")
        compare(next.displayName(home), "")
    }

    function test_createSaveAndReopen() {
        const dialog = createTemporaryObject(panel, root)
        const book = dialog.book
        compare(findChild(dialog, "server").text, "https://meet.example/team")
        const name = findChild(dialog, "roomName")
        compare(name.text, "new-room")
        name.text = "bad room"
        findChild(dialog, "createRoom").click()
        verify(root.warning.includes("Проверьте сервер"))
        compare(book.links.length, 0)
        name.text = "call"
        findChild(dialog, "createRoom").click()
        compare(selected, "https://meet.example/team/call")
        book.setSaved(selected + "?jwt=private", true)
        const next = createTemporaryObject(storage, root)
        compare(next.links.length, 1)
        compare(next.links[0], selected)
        next.setSaved(selected, false)
        compare(next.links.length, 0)
    }
}
