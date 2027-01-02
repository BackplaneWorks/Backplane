package dev.backplane.mobile

import android.app.Activity
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat

// The colours and their names are the desktop's (native/gpui/src/themes, src/web/style.css): one table, read by the Material scheme and by Kit.
internal class BpTokens(
    val bg: Color, val panel: Color, val raise: Color, val line: Color,
    val text: Color, val dim: Color, val faint: Color,
    val accent: Color, val onAccent: Color, val ok: Color, val warn: Color, val bad: Color,
)
internal val bpLight = BpTokens(
    bg = Color(0xFFFAFAF8), panel = Color(0xFFF1F0EC), raise = Color(0xFFE8E7E2), line = Color(0xFFD3D1CA),
    text = Color(0xFF1B1D21), dim = Color(0xFF5B6068), faint = Color(0xFF72777F),
    accent = Color(0xFF1F6FD1), onAccent = Color(0xFFFFFFFF), ok = Color(0xFF1C8550), warn = Color(0xFF9A6700), bad = Color(0xFFC93434),
)
// Dark is the desktop's Workbench (themes/cockpit.json), its look when no theme is chosen.
internal val bpDark = BpTokens(
    bg = Color(0xFF000000), panel = Color(0xFF0D0E10), raise = Color(0xFF181A1D), line = Color(0xFF25272C),
    text = Color(0xFFECEDEE), dim = Color(0xFFA6AAB0), faint = Color(0xFF8A8F98),
    accent = Color(0xFFFF6A00), onAccent = Color(0xFF190800), ok = Color(0xFF58C28A), warn = Color(0xFFE3B341), bad = Color(0xFFF06A6A),
)

// Wallpaper colours must not make ordinary thread controls look like errors.
private fun backplaneScheme(light: Boolean): ColorScheme {
    val t = if (light) bpLight else bpDark
    val bg = t.bg; val panel = t.panel; val raised = t.raise; val line = t.line
    val text = t.text; val dim = t.dim; val accent = t.accent; val onAccent = t.onAccent; val bad = t.bad
    val scheme = if (light) lightColorScheme() else darkColorScheme()
    return scheme.copy(
        primary = accent, onPrimary = onAccent,
        primaryContainer = raised, onPrimaryContainer = text,
        inversePrimary = accent,
        secondary = dim, onSecondary = bg,
        secondaryContainer = raised, onSecondaryContainer = text,
        tertiary = accent, onTertiary = onAccent,
        tertiaryContainer = raised, onTertiaryContainer = text,
        background = bg, onBackground = text,
        surface = bg, onSurface = text,
        surfaceVariant = panel, onSurfaceVariant = dim,
        surfaceTint = Color.Transparent,
        inverseSurface = text, inverseOnSurface = bg,
        error = bad, onError = bg,
        errorContainer = Color(if (light) 0xFFFBE4E6 else 0xFF32131A), onErrorContainer = text,
        outline = dim, outlineVariant = line,
        scrim = Color.Black,
        surfaceBright = raised, surfaceDim = bg,
        surfaceContainerLowest = bg, surfaceContainerLow = panel,
        surfaceContainer = panel, surfaceContainerHigh = raised, surfaceContainerHighest = raised,
    )
}

private val lightScheme = backplaneScheme(true)
private val darkScheme = backplaneScheme(false)
// The phone may be rounder than the desktop: controls 10, cards 12, sheets and dialogs 16 (menus, dialogs, bottom sheets and the navigation indicator follow these).
private val shapes = Shapes(extraSmall = RoundedCornerShape(6.dp), small = RoundedCornerShape(10.dp), medium = RoundedCornerShape(12.dp), large = RoundedCornerShape(16.dp), extraLarge = RoundedCornerShape(20.dp))
/** Interface text (buttons, titles, prose): the system face. Code, paths, ids, meta lines and the small uppercase labels stay [BpMono]. */
val BpUi: FontFamily = FontFamily.Default
/** Corner radius of controls (buttons, fields, chips) and of cards (bubbles, ASKS, tool-call boxes, code blocks). */
val dR = 10.dp
val dRCard = 12.dp
/** A `$skill` pill in a line of text (the theme's extra-small corner). */
val dRPill = 6.dp
val dShape = RoundedCornerShape(dR)
val dShapeCard = RoundedCornerShape(dRCard)
/** Dialogs, and bottom sheets (top corners only). */
val dShapeDialog = RoundedCornerShape(16.dp)
val dShapeSheet = RoundedCornerShape(topStart = 16.dp, topEnd = 16.dp)
// JetBrains Mono (SIL OFL 1.1, res/font) for code and mono labels, ligatures off; body text stays the system face.
val BpMono = FontFamily(Font(R.font.jetbrains_mono_regular, FontWeight.Normal), Font(R.font.jetbrains_mono_bold, FontWeight.Bold))
const val NO_LIGATURES = "calt 0"
// Words are in the system face, those on buttons and tabs too; mono is asked for by name where there is code, a path or an id.
// No extra space between letters: Material's default (0.5 sp on body text, which every plain Text takes) reads loose, and the iPhone and the desktop have none.
private val typography = Typography().run {
    fun TextStyle.close() = copy(letterSpacing = 0.sp)
    Typography(displayLarge.close(), displayMedium.close(), displaySmall.close(), headlineLarge.close(), headlineMedium.close(), headlineSmall.close(), titleLarge.close(), titleMedium.close(), titleSmall.close(),
        bodyLarge.close(), bodyMedium.close(), bodySmall.close(), labelLarge.close(), labelMedium.close(), labelSmall.close())
}

// This device's appearance: light, dark, or the system's. Both explicit
// modes keep their contrast even when the system uses the other mode.
@Composable
fun appDark(theme: String = AppSettings.appearance) = when (theme) { "light" -> false; "dark" -> true; else -> isSystemInDarkTheme() }

/** The 3D viewers' background now: the setting, and for auto the app's light or dark (both read as state, so a change redraws). */
@Composable
fun viewerBackdrop() = ViewerBg.resolve(AppSettings.viewerBg, AppSettings.viewerBgCustom, appDark())

@Composable
fun Theme(theme: String, content: @Composable () -> Unit) {
    val dark = appDark(theme)
    val view = LocalView.current
    SideEffect {
        (view.context as? Activity)?.window?.let { window ->
            WindowCompat.getInsetsController(window, view).apply {
                isAppearanceLightStatusBars = !dark
                isAppearanceLightNavigationBars = !dark
            }
        }
    }
    val scheme = if (dark) darkScheme else lightScheme
    // text with no colour of its own: Material's default is black, also in the dark theme, and only its own surfaces change it
    MaterialTheme(colorScheme = scheme, typography = typography, shapes = shapes) {
        androidx.compose.runtime.CompositionLocalProvider(androidx.compose.material3.LocalContentColor provides scheme.onSurface, content = content)
    }
}
