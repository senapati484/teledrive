package com.teledrive.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.PointF
import android.media.FaceDetector
import android.os.Build
import android.util.Base64
import android.webkit.JavascriptInterface
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File

/**
 * 100% on-device, zero-bloat face detection bridge backed by Android's built-in
 * `android.media.FaceDetector` (zero network calls, 0 KB extra APK size).
 *
 * Includes optional tiny 96x96 WebP face crop generation so the People UI
 * renders instantaneously without re-decoding full photos.
 */
class LocalFaceDetectorBridge(private val context: Context) {
  companion object {
    private const val MAX_DIMENSION = 1024
    private const val MAX_FACES = 12
    private const val MIN_CONFIDENCE = 0.35f
    private const val CROP_SIZE_PX = 96
    private const val CROP_WEBP_QUALITY = 70
    private const val MAX_BASE64_DECODED_BYTES = 4 * 1024 * 1024
    private const val MAX_BASE64_INPUT_CHARS = (MAX_BASE64_DECODED_BYTES * 4) / 3 + 1024
  }

  private fun isWithinRoot(canonical: String, root: String): Boolean {
    if (root.isEmpty()) return false
    val normalized = root.trimEnd('/')
    if (normalized.isEmpty()) return false
    return canonical == normalized || canonical.startsWith("$normalized/")
  }

  private fun isAllowedLocalPath(rawPath: String): Boolean {
    if (rawPath.isBlank()) return false
    val file = File(rawPath)
    val canonical = try {
      file.canonicalPath
    } catch (_: Exception) {
      return false
    }
    val appDataPath = try {
      context.filesDir.canonicalPath
    } catch (_: Exception) {
      ""
    }
    val cachePath = try {
      context.cacheDir.canonicalPath
    } catch (_: Exception) {
      ""
    }
    return isWithinRoot(canonical, appDataPath) ||
      isWithinRoot(canonical, cachePath) ||
      canonical.startsWith("/storage/") ||
      canonical.startsWith("/sdcard/") ||
      canonical.startsWith("/mnt/sdcard/")
  }

  private fun normalizeRgb565(decoded: Bitmap): Pair<Bitmap?, Pair<Int, Int>> {
    // android.media.FaceDetector requires RGB_565 and an even pixel width.
    val scale = minOf(
      1f,
      MAX_DIMENSION.toFloat() / maxOf(decoded.width, decoded.height).toFloat()
    )
    var targetW = maxOf(2, (decoded.width * scale).toInt())
    val targetH = maxOf(2, (decoded.height * scale).toInt())
    if (targetW % 2 != 0) targetW -= 1

    val needsResize = targetW != decoded.width || targetH != decoded.height ||
      decoded.config != Bitmap.Config.RGB_565
    if (!needsResize) {
      return Pair(decoded, Pair(decoded.width, decoded.height))
    }

    val scaled = Bitmap.createScaledBitmap(decoded, targetW, targetH, true)
    if (scaled !== decoded) decoded.recycle()
    val rgb = if (scaled.config == Bitmap.Config.RGB_565) {
      scaled
    } else {
      val converted = scaled.copy(Bitmap.Config.RGB_565, false)
      scaled.recycle()
      converted
    }
    return Pair(rgb, Pair(rgb?.width ?: 0, rgb?.height ?: 0))
  }

  private fun decodeDownscaledRgb565(path: String): Pair<Bitmap?, Pair<Int, Int>> {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(path, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
      return Pair(null, Pair(0, 0))
    }

    var sample = 1
    while (
      bounds.outWidth / sample > MAX_DIMENSION * 2 ||
      bounds.outHeight / sample > MAX_DIMENSION * 2
    ) {
      sample *= 2
    }

    val opts = BitmapFactory.Options().apply {
      inSampleSize = sample
      inPreferredConfig = Bitmap.Config.RGB_565
    }
    val decoded = BitmapFactory.decodeFile(path, opts) ?: return Pair(null, Pair(0, 0))
    return normalizeRgb565(decoded)
  }

  private fun decodeBytesRgb565(bytes: ByteArray): Pair<Bitmap?, Pair<Int, Int>> {
    if (bytes.isEmpty()) return Pair(null, Pair(0, 0))
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
      return Pair(null, Pair(0, 0))
    }

    var sample = 1
    while (
      bounds.outWidth / sample > MAX_DIMENSION * 2 ||
      bounds.outHeight / sample > MAX_DIMENSION * 2
    ) {
      sample *= 2
    }

    val opts = BitmapFactory.Options().apply {
      inSampleSize = sample
      inPreferredConfig = Bitmap.Config.RGB_565
    }
    val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
      ?: return Pair(null, Pair(0, 0))
    return normalizeRgb565(decoded)
  }

  private fun encodeTinyWebpCrop(
    source: Bitmap,
    left: Float,
    top: Float,
    right: Float,
    bottom: Float
  ): String? {
    var cropped: Bitmap? = null
    var thumb: Bitmap? = null
    return try {
      val x = left.toInt().coerceIn(0, source.width - 1)
      val y = top.toInt().coerceIn(0, source.height - 1)
      val cw = (right - left).toInt().coerceIn(1, source.width - x)
      val ch = (bottom - top).toInt().coerceIn(1, source.height - y)
      cropped = Bitmap.createBitmap(source, x, y, cw, ch)
      thumb = Bitmap.createScaledBitmap(cropped, CROP_SIZE_PX, CROP_SIZE_PX, true)
      val out = ByteArrayOutputStream()
      val fmt = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        Bitmap.CompressFormat.WEBP_LOSSY
      } else {
        @Suppress("DEPRECATION")
        Bitmap.CompressFormat.WEBP
      }
      thumb.compress(fmt, CROP_WEBP_QUALITY, out)
      val b64 = Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP)
      "data:image/webp;base64,$b64"
    } catch (_: Exception) {
      null
    } finally {
      if (thumb != null && thumb !== cropped && thumb !== source) thumb.recycle()
      if (cropped != null && cropped !== source) cropped.recycle()
    }
  }

  private fun runDetectorOnBitmap(
    bitmap: Bitmap,
    includeCrops: Boolean,
    result: JSONObject,
    facesJson: JSONArray
  ) {
    val w = bitmap.width
    val h = bitmap.height
    if (w < 2 || h < 2) {
      result.put("error", "decode_failed")
      return
    }

    val found = arrayOfNulls<FaceDetector.Face>(MAX_FACES)
    val detector = FaceDetector(w, h, MAX_FACES)
    val count = detector.findFaces(bitmap, found)
    val mid = PointF()

    for (i in 0 until count) {
      val face = found[i] ?: continue
      val confidence = face.confidence()
      if (confidence < MIN_CONFIDENCE) continue
      face.getMidPoint(mid)
      val eyeDist = face.eyesDistance()
      if (eyeDist <= 0f) continue

      // Approximate head bounding box from inter-ocular distance.
      val boxW = eyeDist * 2.6f
      val boxH = eyeDist * 3.2f
      val left = (mid.x - boxW / 2f).coerceIn(0f, w.toFloat())
      val top = (mid.y - boxH * 0.42f).coerceIn(0f, h.toFloat())
      val right = (mid.x + boxW / 2f).coerceIn(0f, w.toFloat())
      val bottom = (mid.y + boxH * 0.58f).coerceIn(0f, h.toFloat())

      val normW = ((right - left) / w).toDouble()
      val normH = ((bottom - top) / h).toDouble()
      val minSide = minOf(right - left, bottom - top)
      val sizeScore = ((minSide - 24f) / 72f).coerceIn(0f, 1f)
      val quality = (confidence * 0.6f + sizeScore * 0.4f).coerceIn(0f, 1f)

      val item = JSONObject().apply {
        put("x", (left / w).toDouble())
        put("y", (top / h).toDouble())
        put("width", normW)
        put("height", normH)
        put("confidence", confidence.toDouble())
        put("eyeDistance", (eyeDist / w).toDouble())
        put("qualityScore", quality.toDouble())
        if (includeCrops) {
          encodeTinyWebpCrop(bitmap, left, top, right, bottom)?.let {
            put("cropDataUrl", it)
          }
        }
      }
      facesJson.put(item)
    }
    result.put("width", w)
    result.put("height", h)
  }

  private fun detectInternal(absPath: String, includeCrops: Boolean): String {
    val result = JSONObject()
    val facesJson = JSONArray()
    result.put("supported", true)
    result.put("engine", "android-media-facedetector")
    result.put("faces", facesJson)

    if (!isAllowedLocalPath(absPath)) {
      result.put("error", "path_not_allowed")
      return result.toString()
    }
    val file = File(absPath)
    if (!file.exists() || !file.isFile) {
      result.put("error", "file_missing")
      return result.toString()
    }

    var bitmap: Bitmap? = null
    try {
      val (decoded, _) = decodeDownscaledRgb565(file.absolutePath)
      bitmap = decoded
      if (bitmap == null) {
        result.put("error", "decode_failed")
        return result.toString()
      }
      runDetectorOnBitmap(bitmap, includeCrops, result, facesJson)
    } catch (_: OutOfMemoryError) {
      result.put("error", "out_of_memory")
    } catch (err: Exception) {
      result.put("error", err.message ?: "detection_failed")
    } finally {
      bitmap?.recycle()
    }
    return result.toString()
  }

  private fun detectBase64Internal(rawData: String, includeCrops: Boolean): String {
    val result = JSONObject()
    val facesJson = JSONArray()
    result.put("supported", true)
    result.put("engine", "android-media-facedetector")
    result.put("faces", facesJson)

    if (rawData.isBlank()) {
      result.put("error", "empty_input")
      return result.toString()
    }

    var bitmap: Bitmap? = null
    try {
      val payload = rawData.substringAfter("base64,", rawData)
      if (payload.length > MAX_BASE64_INPUT_CHARS) {
        result.put("error", "payload_too_large")
        return result.toString()
      }
      val bytes = Base64.decode(payload, Base64.DEFAULT)
      if (bytes.size > MAX_BASE64_DECODED_BYTES) {
        result.put("error", "payload_too_large")
        return result.toString()
      }
      val (decoded, _) = decodeBytesRgb565(bytes)
      bitmap = decoded
      if (bitmap == null) {
        result.put("error", "decode_failed")
        return result.toString()
      }
      runDetectorOnBitmap(bitmap, includeCrops, result, facesJson)
    } catch (_: OutOfMemoryError) {
      result.put("error", "out_of_memory")
    } catch (err: Exception) {
      result.put("error", err.message ?: "detection_failed")
    } finally {
      bitmap?.recycle()
    }
    return result.toString()
  }

  @JavascriptInterface
  fun isSupported(): Boolean = true

  @JavascriptInterface
  fun detectFacesFromFile(absPath: String): String = detectInternal(absPath, false)

  @JavascriptInterface
  fun detectFacesFromFileWithCrops(absPath: String): String = detectInternal(absPath, true)

  @JavascriptInterface
  fun detectFacesFromBase64(dataUrlOrBase64: String): String =
    detectBase64Internal(dataUrlOrBase64, true)
}
