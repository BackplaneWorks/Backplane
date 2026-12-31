package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CompactChromeTest {
    @Test
    fun portraitAndTabletKeepFullChrome() {
        for (height in listOf(520, 640, 891, 1040, 1280)) {
            val idle = CompactChrome.of(height, imeUp = false)
            assertFalse("height=$height idle compactHeight", idle.compactHeight)
            assertFalse("height=$height idle compactIme", idle.compactIme)
            assertTrue("height=$height idle showOffers", idle.showOffers)
            assertFalse("height=$height idle inlineComposer", idle.inlineComposer)
            assertFalse("height=$height idle tightIme", idle.tightIme)
            assertTrue("height=$height idle showSecondaryComposerChrome", idle.showSecondaryComposerChrome)
            assertTrue("height=$height idle showBarDivider", idle.showBarDivider)
            assertFalse("height=$height idle modalSecretEditor", idle.modalSecretEditor)
            assertEquals("height=$height idle threadComposerMaxLines", 6, idle.threadComposerMaxLines)
            assertEquals("height=$height idle newThreadMaxLines", 8, idle.newThreadMaxLines)
            assertFalse("height=$height idle composerSingleLine", idle.composerSingleLine)

            val typing = CompactChrome.of(height, imeUp = true)
            assertFalse("height=$height ime compactHeight", typing.compactHeight)
            assertFalse("height=$height ime compactIme", typing.compactIme)
            assertFalse("height=$height ime showOffers", typing.showOffers)
            assertFalse("height=$height ime inlineComposer", typing.inlineComposer)
            assertFalse("height=$height ime tightIme", typing.tightIme)
            assertTrue("height=$height ime showSecondaryComposerChrome", typing.showSecondaryComposerChrome)
            assertTrue("height=$height ime showBarDivider", typing.showBarDivider)
            assertFalse("height=$height ime modalSecretEditor", typing.modalSecretEditor)
            assertEquals("height=$height ime threadComposerMaxLines", 6, typing.threadComposerMaxLines)
            assertEquals("height=$height ime newThreadMaxLines", 8, typing.newThreadMaxLines)
            assertFalse("height=$height ime composerSingleLine", typing.composerSingleLine)
        }
    }

    @Test
    fun shortLandscapeDefersOffersAndUsesStableModalSecretEditor() {
        for (height in listOf(336, 360, 387, 411, 480)) {
            val idle = CompactChrome.of(height, imeUp = false)
            val typing = CompactChrome.of(height, imeUp = true)
            assertTrue("height=$height compactHeight", idle.compactHeight)
            assertFalse("height=$height compactIme", idle.compactIme)
            assertFalse("height=$height showOffers", idle.showOffers)
            assertFalse("height=$height inlineComposer", idle.inlineComposer)
            assertFalse("height=$height tightIme", idle.tightIme)
            assertTrue("height=$height showSecondaryComposerChrome", idle.showSecondaryComposerChrome)
            assertTrue("height=$height showBarDivider", idle.showBarDivider)
            assertTrue("height=$height modalSecretEditor", idle.modalSecretEditor)
            assertEquals("height=$height idle threadComposerMaxLines", 6, idle.threadComposerMaxLines)
            assertEquals("height=$height idle newThreadMaxLines", 8, idle.newThreadMaxLines)
            assertFalse("height=$height idle composerSingleLine", idle.composerSingleLine)
            // modalSecretEditor and composerSingleLine must stay invariant across imeUp transitions
            // so SecretBox never loses focus and BasicTextField never restarts input / reopens the IME on Back.
            assertEquals("height=$height modalSecretEditor invariant", idle.modalSecretEditor, typing.modalSecretEditor)
            assertEquals("height=$height composerSingleLine invariant", idle.composerSingleLine, typing.composerSingleLine)
        }
    }

    @Test
    fun shortLandscapeKeyboardInlinesComposerAndHidesSecondaryChrome() {
        // On small (360 dp) and regular (411 dp, ~387 dp usable screenHeightDp) landscape with the soft keyboard up,
        // only ~48 dp remains below DBar: secondary strips and DBar's 1 dp divider collapse, and maxLines drops to 1
        // while keeping composerSingleLine false so dismissing the keyboard never changes ImeOptions.
        for (height in listOf(336, 360, 387)) {
            val tight = CompactChrome.of(height, imeUp = true)
            assertEquals(
                "height=$height",
                CompactChrome(
                    compactHeight = true,
                    compactIme = true,
                    showOffers = false,
                    inlineComposer = true,
                    tightIme = true,
                    showSecondaryComposerChrome = false,
                    showBarDivider = false,
                    modalSecretEditor = true,
                    threadComposerMaxLines = 1,
                    newThreadMaxLines = 1,
                    composerSingleLine = false,
                ),
                tight,
            )
        }

        // At 400–480 dp landscape with IME up, secondary strips also collapse while DBar keeps its divider.
        for (height in listOf(400, 411, 480)) {
            val landscape = CompactChrome.of(height, imeUp = true)
            assertEquals(
                "height=$height",
                CompactChrome(
                    compactHeight = true,
                    compactIme = true,
                    showOffers = false,
                    inlineComposer = true,
                    tightIme = false,
                    showSecondaryComposerChrome = false,
                    showBarDivider = true,
                    modalSecretEditor = true,
                    threadComposerMaxLines = 2,
                    newThreadMaxLines = 2,
                    composerSingleLine = false,
                ),
                landscape,
            )
        }
    }
}
