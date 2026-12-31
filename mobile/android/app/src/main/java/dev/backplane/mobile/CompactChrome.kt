package dev.backplane.mobile

/**
 * Compact chrome decisions for short landscape phone viewports.
 * Keeps thread and new-thread composers usable when vertical space is tight
 * (e.g. 360–480 dp landscape), and keeps the input + primary action inline
 * above the soft keyboard so Send/Start stay visible and tappable.
 */
internal data class CompactChrome(
    val compactHeight: Boolean,
    val compactIme: Boolean,
    val showOffers: Boolean,
    val inlineComposer: Boolean,
    val tightIme: Boolean,
    val showSecondaryComposerChrome: Boolean,
    val showBarDivider: Boolean,
    val modalSecretEditor: Boolean,
    val threadComposerMaxLines: Int,
    val newThreadMaxLines: Int,
    val composerSingleLine: Boolean,
) {
    companion object {
        const val SHORT_HEIGHT_DP = 520
        const val TIGHT_HEIGHT_DP = 400

        fun of(screenHeightDp: Int, imeUp: Boolean): CompactChrome {
            val compactHeight = screenHeightDp < SHORT_HEIGHT_DP
            val compactIme = imeUp && compactHeight
            val tightIme = compactIme && screenHeightDp < TIGHT_HEIGHT_DP
            return CompactChrome(
                compactHeight = compactHeight,
                compactIme = compactIme,
                showOffers = !imeUp && !compactHeight,
                inlineComposer = compactIme,
                tightIme = tightIme,
                showSecondaryComposerChrome = !compactIme,
                showBarDivider = !tightIme,
                // Keyed only on screenHeightDp (never imeUp) so SecretBox never unmounts or loses focus when the keyboard opens.
                modalSecretEditor = compactHeight,
                threadComposerMaxLines = if (tightIme) 1 else if (compactIme) 2 else 6,
                newThreadMaxLines = if (tightIme) 1 else if (compactIme) 2 else 8,
                // Never toggle BasicTextField singleLine with imeUp: changing ImeOptions while focused restarts input and reopens the IME on Back.
                composerSingleLine = false,
            )
        }
    }
}
