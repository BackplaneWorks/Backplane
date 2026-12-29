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

            val typing = CompactChrome.of(height, imeUp = true)
            assertFalse("height=$height ime compactHeight", typing.compactHeight)
            assertFalse("height=$height ime compactIme", typing.compactIme)
            assertFalse("height=$height ime showOffers", typing.showOffers)
            assertFalse("height=$height ime inlineComposer", typing.inlineComposer)
            assertFalse("height=$height ime tightIme", typing.tightIme)
            assertTrue("height=$height ime showSecondaryComposerChrome", typing.showSecondaryComposerChrome)
            assertTrue("height=$height ime showBarDivider", typing.showBarDivider)
            assertFalse("height=$height ime modalSecretEditor", typing.modalSecretEditor)
        }
    }

    @Test
    fun shortLandscapeDefersOffersAndUsesStableModalSecretEditor() {
        for (height in listOf(360, 411, 480)) {
            val idle = CompactChrome.of(height, imeUp = false)
            assertTrue("height=$height compactHeight", idle.compactHeight)
            assertFalse("height=$height compactIme", idle.compactIme)
            assertFalse("height=$height showOffers", idle.showOffers)
            assertFalse("height=$height inlineComposer", idle.inlineComposer)
            assertFalse("height=$height tightIme", idle.tightIme)
            assertTrue("height=$height showSecondaryComposerChrome", idle.showSecondaryComposerChrome)
            assertTrue("height=$height showBarDivider", idle.showBarDivider)
            assertTrue("height=$height modalSecretEditor", idle.modalSecretEditor)
            // modalSecretEditor must stay invariant across imeUp transitions so SecretBox never loses focus/state.
            assertEquals("height=$height modalSecretEditor invariant", idle.modalSecretEditor, CompactChrome.of(height, imeUp = true).modalSecretEditor)
        }
    }

    @Test
    fun shortLandscapeKeyboardInlinesComposerAndHidesSecondaryChrome() {
        // On 360 dp landscape with the soft keyboard up, only 48 dp remains below DBar:
        // secondary strips (pending photos/files, command suggestions, plan banner) and DBar's 1 dp divider collapse.
        val small = CompactChrome.of(360, imeUp = true)
        assertEquals(
            CompactChrome(
                compactHeight = true,
                compactIme = true,
                showOffers = false,
                inlineComposer = true,
                tightIme = true,
                showSecondaryComposerChrome = false,
                showBarDivider = false,
                modalSecretEditor = true,
            ),
            small,
        )

        // At 400–480 dp landscape with IME up, secondary strips also collapse while DBar keeps its divider.
        for (height in listOf(400, 411, 480)) {
            val landscape = CompactChrome.of(height, imeUp = true)
            assertEquals(
                CompactChrome(
                    compactHeight = true,
                    compactIme = true,
                    showOffers = false,
                    inlineComposer = true,
                    tightIme = false,
                    showSecondaryComposerChrome = false,
                    showBarDivider = true,
                    modalSecretEditor = true,
                ),
                landscape,
            )
        }
    }
}
