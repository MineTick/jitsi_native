pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtTest
import "../qml/components"

Item {
    id: root
    width: 430
    height: 480

    QtObject {
        id: stub
        property string sent
        function react(id, emoji) { sent = id + emoji }
        function emoji_catalog() {
            return ["0\t😂\tрадость\tjoy", "1\t👩‍💻\tинженер\tноутбук", "1\t👩🏿‍💻\tинженер\tноутбук",
                    "1\t👍\tпалец\tthumb", "1\t👍🏽\tпалец\tthumb", "1\t🤝\tрукопожатие\thandshake",
                    "1\t🫱🏻‍🫲🏽\tрукопожатие\thandshake", "0\t❤️\tсердце\theart",
                    "0\t💜\tфиолетовое сердце\theart", "3\t🥛\tстакан молока\tмолоко milk",
                    "7\t🔴\tкруг\tcircle", "7\t🔵\tкруг\tcircle", "7\t🔷\tромб\tdiamond"].join("\n")
        }
    }
    Item { id: anchor; x: 360; y: 380; width: 30; height: 30 }
    ReactionPicker { id: picker; backend: stub }

    TestCase {
        name: "ReactionPicker"
        when: windowShown

        function button(key) {
            return findChild(root.Overlay.overlay, key)
        }

        function init() {
            stub.sent = ""
            picker.show(anchor, "id-", null)
            tryVerify(() => picker.reveal === 1)
        }

        function cleanup() {
            picker.close()
            tryCompare(picker, "visible", false)
        }

        function test_quickAndReverse() {
            verify(!button("choose-😂") && !button("choose-😮"))
            const last = button("choose-🥛")
            verify(last.font.pixelSize >= 34)
            verify(last.mapToItem(picker.contentItem, last.width, last.height).x <= picker.availableWidth)
            verify(button("allEmoji").y + button("allEmoji").height <= picker.availableHeight)
            for (const emoji of ["😁", "🫪", "🤯", "🌚", "🫵", "🤡", "🧃", "🥛"])
                verify(!!button("choose-" + emoji))
            mouseClick(button("allEmoji"))
            tryVerify(() => picker.progress > 0)
            picker.expanded = false
            tryCompare(picker, "progress", 0)
            mouseClick(button("choose-🤯"))
            compare(stub.sent, "id-🤯")
        }

        function test_variantQuickAndCancel() {
            compare(picker.catalog.byEmoji["🔴"].options.length, 2)
            mouseClick(button("choose-👍"))
            compare(stub.sent, "")
            tryVerify(() => !!button("variant-👍🏽"))
            keyClick(Qt.Key_Escape)
            tryVerify(() => !button("variant-👍🏽")?.visible)
            verify(picker.visible)
            mouseClick(button("choose-❤️"))
            tryVerify(() => !!button("variant-💜"))
            mouseClick(button("variant-💜"))
            tryCompare(stub, "sent", "id-💜")
        }

        function test_mixedTones() {
            mouseClick(button("allEmoji"))
            tryCompare(picker, "progress", 1)
            button("emojiSearch").text = "🫱🏻‍🫲🏽"
            const grid = button("emojiGrid")
            tryCompare(grid, "count", 1)
            waitForRendering(grid)
            verify(!!button("catalog-🤝"))
            verify(grid.cellWidth >= button("catalog-🤝").width)
            verify(grid.cellHeight >= button("catalog-🤝").height)
            mouseClick(button("catalog-🤝"))
            tryVerify(() => !!button("variant-🫱🏻‍🫲🏽"))
            compare(button("variant-🫱🏻‍🫲🏽").font.pixelSize, button("catalog-🤝").font.pixelSize)
            mouseClick(button("variant-🫱🏻‍🫲🏽"))
            tryCompare(stub, "sent", "id-🫱🏻‍🫲🏽")
        }

        function test_searchAndChoose() {
            mouseClick(button("allEmoji"))
            tryCompare(picker, "progress", 1)
            verify(picker.y >= 0 && picker.y + picker.height <= root.height)
            const search = button("emojiSearch")
            const grid = button("emojiGrid")
            search.text = "молоко"
            tryCompare(grid, "count", 1)
            verify(!!button("catalog-🥛"))
            search.text = "инженер"
            tryCompare(grid, "count", 1)
            waitForRendering(grid)
            mouseClick(button("catalog-👩‍💻"))
            compare(stub.sent, "")
            tryVerify(() => !!button("variant-👩🏿‍💻"))
            mouseClick(button("variant-👩🏿‍💻"))
            tryCompare(stub, "sent", "id-👩🏿‍💻")
            tryCompare(picker, "visible", false)
            picker.show(anchor, "id2-", null)
            tryVerify(() => picker.reveal === 1)
            compare(picker.progress, 0)
            mouseClick(button("choose-🫪"))
            tryCompare(stub, "sent", "id2-🫪")
        }
    }
}
