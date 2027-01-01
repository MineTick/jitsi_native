pragma Singleton
import QtQuick
import "."

QtObject {
    id: root

    readonly property color background: "#040404"
    readonly property color surface: "#141414"
    readonly property color backgroundTertiary: "#292929"
    readonly property color controlHover: "#525252"
    readonly property color textPrimary: "#f7f7ff"
    readonly property color textSecondary: "#a6a8c0"
    readonly property color borderColor: "#3d3d3d"
    readonly property color accent: "#4687ed"
    readonly property color accentHover: "#246fe5"

    readonly property int spacingS: 8
    readonly property int spacingM: 12
    readonly property int radiusL: 8
    readonly property int iconSizeS: 20
    readonly property int iconSizeL: 32

    readonly property var hints: Qt.styleHints
    readonly property bool reducedMotion: (hints.accessibility?.motionPreference ?? 0) === Qt.ReducedMotion
    readonly property int durationFast: reducedMotion ? 0 : 110
    readonly property int durationNormal: reducedMotion ? 0 : 150
    readonly property int durationReveal: reducedMotion ? 0 : 220
    readonly property int durationDismiss: reducedMotion ? 0 : 160
    readonly property int durationPalette: reducedMotion ? 0 : 250
    // Infinite animations stop instead of looping at zero duration
    readonly property int durationAmbient: 6000

    readonly property int easingType: Easing.OutCubic
    readonly property var smoothEasingCurve: [
        0.25, 0, 0.25, 0, 0.5, 0.5,
        0.75, 1, 0.75, 1, 1, 1
    ]

    component QuickFeedback: NumberAnimation {
        duration: Theme.durationFast
        easing.type: Theme.easingType
    }

    component Smooth: NumberAnimation {
        duration: Theme.durationReveal
        easing.type: Easing.BezierSpline
        easing.bezierCurve: Theme.smoothEasingCurve
    }

    component SmoothToggle: Behavior {
        id: toggle
        Smooth { duration: toggle.targetValue ? Theme.durationReveal : Theme.durationDismiss }
    }
}
