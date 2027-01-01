pragma ComponentBehavior: Bound
import QtQuick

Row {
    id: root
    required property int level
    required property color accent
    spacing: 2
    height: 18
    Accessible.ignored: true

    Repeater {
        model: 3
        Rectangle {
            required property int index
            y: (root.height - height) / 2
            width: 4
            height: 4 + Math.min(1, root.level / 75) * [6, 14, 9][index]
            color: Qt.tint(root.accent, "#45ffffff")
            radius: 2
            Behavior on height { Theme.QuickFeedback {} }
        }
    }
}
