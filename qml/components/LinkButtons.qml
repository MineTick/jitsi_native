import QtQuick

Row {
    id: root
    required property var book
    required property string link
    property string meetingCode
    readonly property string url: book ? book.clean(link) : ""
    readonly property bool saved: !!book && book.links.includes(url)
    property bool removable: false
    property string nickname
    enabled: url !== ""
    opacity: enabled ? 1 : 0.4
    Behavior on opacity { Theme.QuickFeedback {} }

    IconButton {
        objectName: "copyInvitation"
        iconName: feedback.running ? "check" : "copy"
        iconSize: 19
        iconColor: feedback.running ? "#1ec26a" : "#c2c2c2"
        text: feedback.running ? qsTr("Скопировано") : qsTr("Скопировать ссылку без токена")
        onClicked: {
            root.book.backend.copy_link(root.url, root.meetingCode)
            feedback.restart()
        }
        Timer { id: feedback; interval: 1500 }
    }
    IconButton {
        objectName: "bookmark"
        iconName: root.removable ? "close" : "star"
        iconSize: Theme.iconSizeS
        iconColor: root.saved && !root.removable ? "#ffd600" : "#c2c2c2"
        text: root.saved ? qsTr("Убрать из сохранённых") : qsTr("Сохранить комнату")
        onClicked: {
            const add = !root.saved
            root.book.setSaved(root.url, add)
            if (add && root.nickname.trim())
                root.book.remember(root.url, root.nickname, "")
        }
    }
}
