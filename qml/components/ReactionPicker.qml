pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Popup {
    id: root
    required property var backend
    property string targetId
    property var reactions
    property var catalog
    property real edge
    property real anchorY
    property bool above
    property bool expanded: false
    property real reveal: 0
    property real progress: expanded ? 1 : 0
    readonly property real fullHeight: Math.min(460, (parent?.height ?? 476) - 2 * margins)
    readonly property real quickHeight: quick.implicitHeight + 2 * padding
    readonly property real menuHeight: quickHeight + (fullHeight - quickHeight) * progress
    readonly property var categories: ["😀", "👋", "🐻", "🍏", "🚀", "⚽", "💡", "💜", "🏳️"]
    readonly property var names: [qsTr("Эмоции"), qsTr("Люди и жесты"), qsTr("Природа"), qsTr("Еда"),
                                 qsTr("Путешествия"), qsTr("Занятия"), qsTr("Предметы"), qsTr("Символы"), qsTr("Флаги")]
    objectName: "reactionPicker"
    parent: Overlay.overlay
    margins: 8
    width: quick.width + 2 * padding + (catalogLoader.width - quick.width) * progress
    height: 36 + (menuHeight - 36) * reveal
    x: Math.max(margins, edge - width)
    y: Math.min((parent?.height ?? 476) - height - margins, Math.max(margins, above ? anchorY - height : anchorY))
    padding: 10
    clip: true
    focus: true
    opacity: Math.min(1, reveal * 2)
    closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside
    Behavior on progress {
        enabled: root.visible
        MenuReveal { ms: 210 }
    }
    background: Rectangle { radius: 16; color: "#222326"; border.color: "#484b54" }
    enter: Transition { MenuReveal { target: root; property: "reveal"; to: 1 } }
    exit: Transition { MenuReveal { target: root; property: "reveal"; to: 0 } }
    onClosed: {
        variants.close()
        reactions = null
        expanded = false
    }

    // Keep the reveal reversible like Chromatic's SortControl
    component MenuReveal: Tween {
        ms: 150
        easing.type: Easing.BezierSpline
        easing.bezierCurve: [0.25, 0, 0.25, 0, 0.5, 0.5, 0.75, 1, 0.75, 1, 1, 1]
    }

    function show(button, messageId, list) {
        if (!catalog)
            catalog = groupCatalog(backend.emoji_catalog ? backend.emoji_catalog() : "")
        const pos = button.mapToItem(parent, button.width, 0)
        edge = pos.x
        above = pos.y > quickHeight + 12
        anchorY = above ? pos.y - 4 : pos.y + button.height + 4
        targetId = messageId
        reactions = list
        open()
    }

    function groupCatalog(tsv: string): var {
        // Unicode uses separate people for two different skin tones
        const aliases = {
            "🫱‍🫲": "🤝", "👩‍🤝‍👩": "👭", "👩‍🤝‍👨": "👫", "👨‍🤝‍👨": "👬",
            "🧑‍❤‍💋‍🧑": "💏", "🧑‍❤‍🧑": "💑",
            "🧑‍🐰‍🧑": "👯", "👨‍🐰‍👨": "👯‍♂", "👩‍🐰‍👩": "👯‍♀",
            "🧑‍🫯‍🧑": "🤼", "👨‍🫯‍👨": "🤼‍♂", "👩‍🫯‍👩": "🤼‍♀"
        }
        for (const colors of ["❤🩷🧡💛💚💙🩵💜🤎🖤🩶🤍", "🔴🟠🟡🟢🔵🟣🟤⚫⚪", "🟥🟧🟨🟩🟦🟪🟫⬛⬜",
                              "◼◻", "◾◽", "▪▫", "🔷🔶", "🔹🔸", "🔲🔳", "❗❕", "❓❔", "📕📗📘📙", "🍎🍏"]) {
            const first = String.fromCodePoint(colors.codePointAt(0))
            for (const symbol of colors)
                aliases[symbol] = first
        }
        const groups = {}
        const byEmoji = {}
        for (const row of tsv.split("\n")) {
            const [category, emoji, name] = row.split("\t")
            if (!emoji)
                continue
            const base = emoji.replace(/\uD83C[\uDFFB-\uDFFF]|\uFE0F/g, "")
            const key = aliases[base] ?? base
            if (!groups[key])
                groups[key] = {category, emoji, name, options: [], search: ""}
            const group = groups[key]
            group.options.push({emoji, name})
            group.search += row.slice(2).toLowerCase().replace(/ё/g, "е") + "\n"
            byEmoji[emoji] = group
        }
        return {rows: Object.values(groups), byEmoji}
    }

    function mine(emoji: string): bool {
        const list = reactions
        for (let i = 0; list && i < list.count; ++i)
            if (list.get(i).emoji === emoji)
                return list.get(i).mine
        return false
    }

    function send(emoji: string) {
        backend.react(targetId, emoji)
        variants.close()
        close()
    }

    component Choice: EmojiButton {
        id: choice
        readonly property var group: root.catalog?.byEmoji[emoji]
        readonly property bool multiple: (group?.options.length ?? 0) > 1
        mine: multiple ? group.options.some(option => root.mine(option.emoji)) : root.mine(emoji)
        Accessible.description: multiple ? qsTr("Выбрать вариант") : mine ? qsTr("Снять реакцию") : ""
        onClicked: multiple ? variants.show(this, group.options) : root.send(emoji)
        Rectangle {
            anchors { bottom: parent.bottom; right: parent.right; margins: 4 }
            width: 5
            height: 5
            radius: 2.5
            visible: choice.multiple
            color: choice.mine ? "#99bbf3" : "#979aa6"
        }
    }

    Popup {
        id: variants
        property var options: []
        parent: Overlay.overlay
        padding: 8
        margins: 8
        focus: true
        background: Rectangle { radius: 17; color: "#34363d"; border.color: "#616471" }
        enter: Transition {
            MenuReveal { property: "opacity"; from: 0; to: 1 }
            MenuReveal { property: "scale"; from: 0.9; to: 1 }
        }
        exit: Transition {
            MenuReveal { property: "opacity"; to: 0; ms: 115 }
            MenuReveal { property: "scale"; to: 0.95; ms: 115 }
        }
        onClosed: options = []
        function show(button, items) {
            options = items
            variantGrid.forceLayout()
            const pos = button.mapToItem(parent, button.width / 2, 0)
            const above = pos.y > implicitHeight + 12
            x = Math.round(pos.x - implicitWidth / 2)
            y = above ? pos.y - implicitHeight - 4 : pos.y + button.height + 4
            transformOrigin = above ? Item.Bottom : Item.Top
            open()
        }
        contentItem: Grid {
            id: variantGrid
            columns: 6
            Repeater {
                model: variants.options
                EmojiButton {
                    required property var modelData
                    objectName: "variant-" + emoji
                    emoji: modelData.emoji
                    mine: root.mine(emoji)
                    Accessible.name: modelData.name
                    ToolTip.visible: hovered || visualFocus
                    ToolTip.text: modelData.name
                    ToolTip.delay: 350
                    onClicked: root.send(emoji)
                }
            }
        }
    }

    contentItem: Item {
        enabled: !root.exit.running
        Column {
            id: quick
            width: quickGrid.implicitWidth
            opacity: 1 - root.progress
            enabled: !root.expanded
            visible: opacity > 0
            x: -18 * root.progress
            Grid {
                id: quickGrid
                columns: 6
                Repeater {
                    model: ["👍", "❤️", "😁", "🔥", "👏", "🎉", "😍", "🫪", "😢", "🙏", "🤔", "👎",
                            "🤯", "🌚", "🫵", "🤡", "🧃", "🥛"]
                    Choice {
                        required property string modelData
                        objectName: "choose-" + emoji
                        emoji: modelData
                    }
                }
            }
            ActionButton {
                objectName: "allEmoji"
                width: parent.width
                height: 36
                flat: true
                text: qsTr("Все эмодзи")
                icon { source: "../icons/arrow.svg"; color: "#99bbf3"; width: 17; height: 17 }
                onClicked: root.expanded = true
            }
        }

        Loader {
            id: catalogLoader
            width: 360
            height: root.fullHeight - 2 * root.padding
            active: root.expanded || root.progress > 0
            opacity: root.progress
            enabled: root.expanded
            visible: opacity > 0
            x: 16 * (1 - root.progress)
            sourceComponent: ColumnLayout {
                id: library
                property int category: 0
                readonly property var rows: root.catalog.rows
                readonly property string query: search.text.trim().toLowerCase().replace(/ё/g, "е")
                spacing: 6
                RowLayout {
                    IconButton {
                        objectName: "quickEmoji"
                        text: qsTr("Быстрые реакции")
                        iconName: "arrow"
                        rotation: 180
                        Layout.preferredHeight: 36
                        Layout.preferredWidth: 34
                        onClicked: root.expanded = false
                    }
                    ChromaticTextField {
                        id: search
                        objectName: "emojiSearch"
                        placeholderText: qsTr("Поиск эмодзи")
                        clearable: true
                        maximumLength: 80
                        Layout.fillWidth: true
                        Layout.preferredHeight: 38
                        Component.onCompleted: forceActiveFocus()
                        onAccepted: if (grid.count === 1 && grid.currentItem)
                            (grid.currentItem as EmojiButton).click()
                    }
                }
                Row {
                    Layout.alignment: Qt.AlignHCenter
                    Repeater {
                        model: root.categories
                        EmojiButton {
                            required property int index
                            required property string modelData
                            width: 40
                            height: 40
                            font.pixelSize: 28
                            emoji: modelData
                            mine: library.query === "" && index === library.category
                            Accessible.name: root.names[index]
                            ToolTip.visible: hovered || visualFocus
                            ToolTip.text: root.names[index]
                            ToolTip.delay: 350
                            onClicked: {
                                search.clear()
                                library.category = index
                                grid.positionViewAtBeginning()
                            }
                        }
                    }
                }
                GridView {
                    id: grid
                    objectName: "emojiGrid"
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    cellWidth: 50
                    cellHeight: cellWidth
                    Layout.leftMargin: 5
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    ScrollBar.vertical: ScrollBar { width: 5 }
                    model: {
                        const query = library.query
                        const group = String(library.category)
                        if (!query)
                            return library.rows.filter(row => row.category === group)
                        const terms = query.split(/\s+/)
                        return library.rows.filter(row => terms.every(term => row.search.includes(term)))
                    }
                    onModelChanged: currentIndex = 0
                    delegate: Choice {
                        required property var modelData
                        emoji: modelData.emoji
                        objectName: "catalog-" + emoji
                        Accessible.name: modelData.name
                        ToolTip.visible: hovered || visualFocus
                        ToolTip.text: modelData.name
                        ToolTip.delay: 350
                    }
                    Label {
                        anchors.centerIn: parent
                        visible: grid.count === 0
                        color: "#bec3cd"
                        text: qsTr("Ничего не найдено")
                    }
                }
            }
        }
    }
}
