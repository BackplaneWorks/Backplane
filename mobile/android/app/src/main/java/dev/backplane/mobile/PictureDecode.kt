package dev.backplane.mobile

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext

// Layout bounds do not limit decode memory. In particular a small, highly compressible
// drawing can expand to hundreds of MiB before Compose gets a chance to scale it.
internal object PictureDecode {
    const val PREVIEW = 1400
    const val VIEWER = 4096
    private val slots = Semaphore(2)

    // BitmapFactory rounds down to a power of two. Round dimensions up here, including
    // the short side of a panorama, so the decoded buffer fits both limits.
    fun sample(width: Int, height: Int, side: Int): Int? {
        if (width <= 0 || height <= 0 || side <= 0) return null
        val pixels = if (side <= PREVIEW) 1_500_000L else 8_000_000L
        var n = 1
        while (true) {
            val w = (width - 1) / n + 1
            val h = (height - 1) / n + 1
            if (maxOf(w, h) <= side && w.toLong() * h <= pixels) return n
            if (n >= 1 shl 30) return null
            n *= 2
        }
    }

    suspend fun bitmap(bytes: ByteArray, side: Int): ImageBitmap? = slots.withPermit {
        withContext(Dispatchers.Default) {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
            val n = sample(bounds.outWidth, bounds.outHeight, side) ?: return@withContext null
            fun read(scale: Int): ImageBitmap? {
                val options = BitmapFactory.Options().apply {
                    inSampleSize = scale
                    inPreferredConfig = Bitmap.Config.ARGB_8888
                }
                return try {
                    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)?.asImageBitmap()
                } catch (_: OutOfMemoryError) {
                    null
                }
            }
            read(n) ?: read(n * 2)
        }
    }
}
