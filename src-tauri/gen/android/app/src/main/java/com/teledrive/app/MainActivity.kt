package com.teledrive.app

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.OpenableColumns
import android.provider.Settings
import android.util.Base64
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebView
import org.json.JSONObject
import androidx.activity.enableEdgeToEdge
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.FileInputStream
import java.io.InputStream
import java.nio.ByteBuffer
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

class MainActivity : TauriActivity() {
  companion object {
    private const val NOTIFICATION_PERMISSION_REQUEST_CODE = 1001
    private const val STORAGE_PERMISSION_REQUEST_CODE = 1002
    private const val PREFS_NAME = "teledrive_native_prefs"
    private const val PREF_KEY_NOTIF_REQUESTED = "notification_permission_requested"
  }

  private var appWebView: WebView? = null
  private val mainHandler = Handler(Looper.getMainLooper())
  private val keepAliveRunnable = Runnable { assertWebViewAwake() }
  private val pickerExecutor = Executors.newSingleThreadExecutor()
  private val lazyPickedUris = ConcurrentHashMap<String, Uri>()

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    setupNotificationChannels()
    requestNotificationPermission()
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    appWebView = webView
    TransferForegroundService.onTransferAction = { action ->
      dispatchTransferActionEvent(action)
    }
    webView.addJavascriptInterface(AndroidStorageBridge(), "TeleDriveAndroidStorage")
    webView.addJavascriptInterface(AndroidTransferBridge(), "TeleDriveAndroidTransfers")
    webView.addJavascriptInterface(AndroidPickerBridge(), "TeleDriveAndroidPicker")
    webView.addJavascriptInterface(LocalFaceDetectorBridge(this), "TeleDriveAndroidFaces")
  }

  private fun dispatchTransferActionEvent(action: String) {
    val webView = appWebView ?: return
    val safe = when (action) {
      "pause", "resume", "cancel" -> action
      else -> return
    }
    webView.post {
      try {
        webView.evaluateJavascript(
          "window.dispatchEvent(new CustomEvent('teledrive:android-transfer-action',{detail:{action:'$safe'}}))",
          null
        )
      } catch (_: Exception) {}
    }
  }

  private fun dispatchForegroundServiceError(message: String) {
    val webView = appWebView ?: return
    val quoted = JSONObject.quote(message)
      .replace("\u2028", "\\u2028")
      .replace("\u2029", "\\u2029")
    webView.post {
      try {
        webView.evaluateJavascript(
          "window.dispatchEvent(new CustomEvent('teledrive:android-fgs-error',{detail:{message:$quoted}}))",
          null
        )
      } catch (_: Exception) {}
    }
  }

  override fun onResume() {
    TransferForegroundService.isAppForeground = true
    mainHandler.removeCallbacks(keepAliveRunnable)
    super.onResume()
    appWebView?.let { webView ->
      try {
        webView.dispatchWindowVisibilityChanged(View.VISIBLE)
        webView.onResume()
        webView.resumeTimers()
      } catch (_: Exception) {}
    }
    TransferForegroundService.cancelCompletionNotification(this)
    dispatchNotificationPermissionState()
    dispatchStoragePermissionState()
    dispatchBatteryOptimizationState()
  }

  override fun onRequestPermissionsResult(
    requestCode: Int,
    permissions: Array<out String>,
    grantResults: IntArray
  ) {
    super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    if (requestCode == STORAGE_PERMISSION_REQUEST_CODE) {
      dispatchStoragePermissionState()
    } else if (requestCode == NOTIFICATION_PERMISSION_REQUEST_CODE) {
      dispatchNotificationPermissionState()
      dispatchBatteryOptimizationState()
    }
  }

  private fun hasBackupStoragePermissionInternal(): Boolean {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      Environment.isExternalStorageManager()
    } else {
      ContextCompat.checkSelfPermission(
        this,
        Manifest.permission.READ_EXTERNAL_STORAGE
      ) == PackageManager.PERMISSION_GRANTED
    }
  }

  private fun dispatchStoragePermissionState() {
    val webView = appWebView ?: return
    val granted = hasBackupStoragePermissionInternal()
    webView.post {
      webView.evaluateJavascript(
        "window.dispatchEvent(new CustomEvent('teledrive:android-storage-permission',{detail:{granted:$granted}}))",
        null
      )
    }
  }

  private fun isIgnoringBatteryOptimizationsInternal(): Boolean {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
      return true
    }
    val powerManager = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return true
    return powerManager.isIgnoringBatteryOptimizations(packageName)
  }

  private fun hasNotificationPermissionInternal(): Boolean {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
      return true
    }
    return ContextCompat.checkSelfPermission(
      this,
      Manifest.permission.POST_NOTIFICATIONS
    ) == PackageManager.PERMISSION_GRANTED
  }

  private fun dispatchNotificationPermissionState() {
    val webView = appWebView ?: return
    val granted = hasNotificationPermissionInternal()
    webView.post {
      webView.evaluateJavascript(
        "window.dispatchEvent(new CustomEvent('teledrive:android-notification-permission',{detail:{granted:$granted}}))",
        null
      )
    }
  }

  private fun dispatchBatteryOptimizationState() {
    val webView = appWebView ?: return
    val ignoring = isIgnoringBatteryOptimizationsInternal()
    webView.post {
      webView.evaluateJavascript(
        "window.dispatchEvent(new CustomEvent('teledrive:android-battery-optimization',{detail:{ignoring:$ignoring}}))",
        null
      )
    }
  }

  private fun assertWebViewAwake() {
    if (!TransferForegroundService.isTransferActive || TransferForegroundService.isAppForeground) {
      return
    }
    val webView = appWebView ?: return
    try {
      // Re-assert View.VISIBLE so Chromium AwContents keeps sandboxed renderer
      // priority and does not clamp JS timers or throttle WebSocket uploads.
      webView.dispatchWindowVisibilityChanged(View.VISIBLE)
      webView.onResume()
      webView.resumeTimers()
    } catch (_: Exception) {}
  }

  private fun keepWebViewAliveIfTransferring() {
    if (!TransferForegroundService.isTransferActive) return
    mainHandler.removeCallbacks(keepAliveRunnable)
    mainHandler.post(keepAliveRunnable)
    // WindowManagerGlobal.setStoppedState(true) dispatches View.GONE shortly after onStop();
    // re-assert visibility once window stop transition settles.
    mainHandler.postDelayed(keepAliveRunnable, 120L)
    mainHandler.postDelayed(keepAliveRunnable, 400L)
  }

  private inner class AndroidStorageBridge {
    @JavascriptInterface
    fun hasBackupStoragePermission(): Boolean {
      return hasBackupStoragePermissionInternal()
    }

    @JavascriptInterface
    fun requestBackupStoragePermission(): String {
      if (hasBackupStoragePermissionInternal()) {
        return "granted"
      }
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        runOnUiThread {
          try {
            val intent = Intent(
              Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
              Uri.fromParts("package", packageName, null)
            )
            startActivity(intent)
          } catch (_: ActivityNotFoundException) {
            try {
              startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
            } catch (_: Exception) {}
          } catch (_: Exception) {}
        }
        return "settings_opened"
      }

      runOnUiThread {
        ActivityCompat.requestPermissions(
          this@MainActivity,
          arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE),
          STORAGE_PERMISSION_REQUEST_CODE
        )
      }
      return "prompted"
    }
  }

  private inner class AndroidTransferBridge {
    @JavascriptInterface
    fun updateTransferState(
      active: Boolean,
      title: String,
      body: String,
      progress: Int,
      indeterminate: Boolean,
      kind: String,
      summaryTitle: String,
      summaryBody: String
    ) {
      TransferForegroundService.isTransferActive = active
      mainHandler.post {
        try {
          if (active) {
            val intent = Intent(this@MainActivity, TransferForegroundService::class.java).apply {
              action = TransferForegroundService.ACTION_UPDATE_STATE
              putExtra(TransferForegroundService.EXTRA_TITLE, title)
              putExtra(TransferForegroundService.EXTRA_BODY, body)
              putExtra(TransferForegroundService.EXTRA_PROGRESS, progress.coerceIn(0, 100))
              putExtra(TransferForegroundService.EXTRA_INDETERMINATE, indeterminate)
              putExtra(TransferForegroundService.EXTRA_KIND, kind)
            }
            ContextCompat.startForegroundService(this@MainActivity, intent)
            if (!TransferForegroundService.isAppForeground) {
              assertWebViewAwake()
            }
          } else {
            mainHandler.removeCallbacks(keepAliveRunnable)
            stopService(Intent(this@MainActivity, TransferForegroundService::class.java))
            if (summaryTitle.isNotBlank()) {
              TransferForegroundService.postCompletionNotification(
                this@MainActivity,
                summaryTitle,
                summaryBody
              )
            }
            if (!TransferForegroundService.isAppForeground) {
              appWebView?.let { webView ->
                try {
                  webView.dispatchWindowVisibilityChanged(View.GONE)
                  webView.onPause()
                } catch (_: Exception) {}
              }
            }
          }
        } catch (err: Exception) {
          // Surface background-start failures so JS does not assume FGS is protecting transfers.
          dispatchForegroundServiceError(err.message ?: err.javaClass.simpleName)
        }
      }
    }

    @JavascriptInterface
    fun isIgnoringBatteryOptimizations(): Boolean {
      return isIgnoringBatteryOptimizationsInternal()
    }

    @JavascriptInterface
    fun requestIgnoreBatteryOptimizations(): String {
      if (isIgnoringBatteryOptimizationsInternal()) {
        return "granted"
      }
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
        runOnUiThread {
          try {
            val intent = Intent(
              Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
              Uri.fromParts("package", packageName, null)
            )
            startActivity(intent)
          } catch (_: ActivityNotFoundException) {
            try {
              startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
            } catch (_: Exception) {}
          } catch (_: Exception) {}
        }
        return "settings_opened"
      }
      return "granted"
    }

    @JavascriptInterface
    fun hasNotificationPermission(): Boolean {
      return hasNotificationPermissionInternal()
    }

    @JavascriptInterface
    fun isAppInForeground(): Boolean {
      return TransferForegroundService.isAppForeground
    }

    @JavascriptInterface
    fun isOnUnmeteredNetwork(): Boolean {
      return try {
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
          ?: return true
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
          val network = cm.activeNetwork ?: return false
          val caps = cm.getNetworkCapabilities(network) ?: return false
          caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) ||
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
        } else {
          @Suppress("DEPRECATION")
          val info = cm.activeNetworkInfo ?: return false
          @Suppress("DEPRECATION")
          info.isConnected && info.type == ConnectivityManager.TYPE_WIFI
        }
      } catch (_: Exception) {
        true
      }
    }

    @JavascriptInterface
    fun isCharging(): Boolean {
      return try {
        val intent = registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
          ?: return true
        val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
        status == BatteryManager.BATTERY_STATUS_CHARGING ||
          status == BatteryManager.BATTERY_STATUS_FULL
      } catch (_: Exception) {
        true
      }
    }

    @JavascriptInterface
    fun requestNotificationPermissionPrompt(): String {
      if (hasNotificationPermissionInternal()) {
        dispatchNotificationPermissionState()
        return "granted"
      }
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val alreadyRequested = prefs.getBoolean(PREF_KEY_NOTIF_REQUESTED, false)
        val canShowRationale = ActivityCompat.shouldShowRequestPermissionRationale(
          this@MainActivity,
          Manifest.permission.POST_NOTIFICATIONS
        )
        if (alreadyRequested && !canShowRationale) {
          runOnUiThread {
            try {
              val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
              }
              startActivity(intent)
            } catch (_: ActivityNotFoundException) {
              try {
                startActivity(
                  Intent(
                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", packageName, null)
                  )
                )
              } catch (_: Exception) {}
            } catch (_: Exception) {}
          }
          return "settings_opened"
        }
      }
      runOnUiThread {
        requestNotificationPermission()
      }
      return "prompted"
    }

    @JavascriptInterface
    fun sendAlertNotification(title: String, body: String): Boolean {
      if (title.isBlank() || !hasNotificationPermissionInternal()) return false
      mainHandler.post {
        try {
          TransferForegroundService.postCompletionNotification(
            this@MainActivity,
            title,
            body
          )
        } catch (_: Exception) {}
      }
      return true
    }
  }

  private fun dispatchPickedFiles(filesJson: String) {
    val webView = appWebView ?: return
    val safeJson = filesJson
      .replace("\u2028", "\\u2028")
      .replace("\u2029", "\\u2029")
    webView.post {
      webView.evaluateJavascript(
        "window.dispatchEvent(new CustomEvent('teledrive:android-files-picked',{detail:{files:$safeJson}}))",
        null
      )
    }
  }

  private fun readLazyUriChunk(uri: Uri, offset: Long, length: Int): ByteArray? {
    // Prefer O(1) random-access seek via AssetFileDescriptor channel.
    try {
      contentResolver.openAssetFileDescriptor(uri, "r")?.use { afd ->
        val declared = afd.declaredLength
        if (declared >= 0L && offset >= declared) {
          return ByteArray(0)
        }
        val effectiveLen = if (declared >= 0L) {
          minOf(length.toLong(), declared - offset).toInt()
        } else {
          length
        }
        if (effectiveLen <= 0) return ByteArray(0)
        val out = ByteArray(effectiveLen)
        val buf = ByteBuffer.wrap(out)
        FileInputStream(afd.fileDescriptor).use { fis ->
          val ch = fis.channel
          ch.position(afd.startOffset + offset)
          while (buf.hasRemaining()) {
            val read = ch.read(buf)
            if (read <= 0) break
          }
        }
        val total = buf.position()
        return if (total == effectiveLen) out else out.copyOf(total)
      }
    } catch (_: Exception) {
      // Fall back to sequential InputStream skip for non-seekable virtual URIs.
    }

    return try {
      contentResolver.openInputStream(uri)?.use { stream ->
        skipFully(stream, offset)
        val out = ByteArrayOutputStream(length)
        val scratch = ByteArray(minOf(length, 64 * 1024))
        var remaining = length
        while (remaining > 0) {
          val n = stream.read(scratch, 0, minOf(scratch.size, remaining))
          if (n <= 0) break
          out.write(scratch, 0, n)
          remaining -= n
        }
        out.toByteArray()
      }
    } catch (_: Exception) {
      null
    }
  }

  private fun skipFully(stream: InputStream, bytesToSkip: Long) {
    var remaining = bytesToSkip
    val discard = ByteArray(16 * 1024)
    while (remaining > 0L) {
      val skipped = stream.skip(remaining)
      if (skipped > 0L) {
        remaining -= skipped
        continue
      }
      val n = stream.read(discard, 0, minOf(discard.size.toLong(), remaining).toInt())
      if (n <= 0) break
      remaining -= n.toLong()
    }
  }

  private inner class AndroidPickerBridge {
    @JavascriptInterface
    fun pickFiles(): Boolean {
      runOnUiThread {
        try {
          val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
          }
          launchActivityForResult(intent) { result ->
            val dataIntent = result?.data
            val uris = ArrayList<Uri>()
            if (result?.resultCode == RESULT_OK && dataIntent != null) {
              val clip = dataIntent.clipData
              if (clip != null) {
                for (i in 0 until clip.itemCount) {
                  clip.getItemAt(i)?.uri?.let { uris.add(it) }
                }
              } else {
                dataIntent.data?.let { uris.add(it) }
              }
            }
            if (uris.isEmpty()) {
              dispatchPickedFiles("[]")
              return@launchActivityForResult
            }
            // Return from the picker immediately; resolve lightweight metadata off the UI thread.
            pickerExecutor.execute {
              val arr = JSONArray()
              for (uri in uris) {
                try {
                  try {
                    contentResolver.takePersistableUriPermission(
                      uri,
                      Intent.FLAG_GRANT_READ_URI_PERMISSION
                    )
                  } catch (_: Exception) {
                    // Best-effort; transient grant remains valid for the current process.
                  }
                  var displayName: String? = null
                  var size = -1L
                  contentResolver.query(
                    uri,
                    arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                    null,
                    null,
                    null
                  )?.use { cursor ->
                    if (cursor.moveToFirst()) {
                      val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                      if (nameIdx >= 0 && !cursor.isNull(nameIdx)) {
                        displayName = cursor.getString(nameIdx)
                      }
                      val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                      if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        size = cursor.getLong(sizeIdx)
                      }
                    }
                  }
                  if (size <= 0L) {
                    try {
                      contentResolver.openAssetFileDescriptor(uri, "r")?.use { afd ->
                        if (afd.length > 0L) size = afd.length
                      }
                    } catch (_: Exception) {}
                  }
                  val mime = contentResolver.getType(uri) ?: "application/octet-stream"
                  val safeName = displayName?.takeIf { it.isNotBlank() }
                    ?: uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
                    ?: "file"
                  val handleId = UUID.randomUUID().toString()
                  lazyPickedUris[handleId] = uri
                  val obj = JSONObject()
                  obj.put("id", handleId)
                  obj.put("name", safeName)
                  obj.put("size", maxOf(0L, size))
                  obj.put("mime", mime)
                  arr.put(obj)
                } catch (_: Exception) {
                  // Skip individual unreadable URI without aborting the entire batch.
                }
              }
              dispatchPickedFiles(arr.toString())
            }
          }
        } catch (_: Exception) {
          dispatchPickedFiles("[]")
        }
      }
      return true
    }

    @JavascriptInterface
    fun readChunk(id: String, offset: Double, length: Int): String {
      val uri = lazyPickedUris[id] ?: return ""
      if (length <= 0 || length > 4 * 1024 * 1024 || offset < 0.0 || !offset.isFinite()) {
        return ""
      }
      val chunk = readLazyUriChunk(uri, offset.toLong(), length) ?: return ""
      return Base64.encodeToString(chunk, Base64.NO_WRAP)
    }

    @JavascriptInterface
    fun releaseFile(id: String) {
      lazyPickedUris.remove(id)
    }
  }

  private fun setupNotificationChannels() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      val notificationManager = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
      val transferChannel = NotificationChannel(
        "teledrive_transfers",
        "Transfers & Sync",
        NotificationManager.IMPORTANCE_LOW
      ).apply {
        description = "Shows upload, download, and device backup progress"
      }
      val alertsChannel = NotificationChannel(
        "teledrive_alerts",
        "TeleDrive Notifications",
        NotificationManager.IMPORTANCE_DEFAULT
      ).apply {
        description = "General notifications and storage alerts"
      }
      notificationManager?.createNotificationChannel(transferChannel)
      notificationManager?.createNotificationChannel(alertsChannel)
    }
  }

  private fun requestNotificationPermission() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      if (ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
        getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
          .edit()
          .putBoolean(PREF_KEY_NOTIF_REQUESTED, true)
          .apply()
        ActivityCompat.requestPermissions(
          this,
          arrayOf(Manifest.permission.POST_NOTIFICATIONS),
          NOTIFICATION_PERMISSION_REQUEST_CODE
        )
      }
    }
  }

  override fun onWindowFocusChanged(hasFocus: Boolean) {
    super.onWindowFocusChanged(hasFocus)
    if (!hasFocus && TransferForegroundService.isTransferActive && !TransferForegroundService.isAppForeground) {
      keepWebViewAliveIfTransferring()
    }
  }

  override fun onPause() {
    TransferForegroundService.isAppForeground = false
    super.onPause()
    keepWebViewAliveIfTransferring()
  }

  override fun onStop() {
    super.onStop()
    keepWebViewAliveIfTransferring()
  }

  override fun onTrimMemory(level: Int) {
    super.onTrimMemory(level)
    if (level >= TRIM_MEMORY_BACKGROUND || level == TRIM_MEMORY_RUNNING_LOW || level == TRIM_MEMORY_RUNNING_CRITICAL) {
      dispatchLowMemoryEvent(level)
    }
  }

  override fun onLowMemory() {
    super.onLowMemory()
    dispatchLowMemoryEvent(TRIM_MEMORY_COMPLETE)
  }

  private fun dispatchLowMemoryEvent(level: Int) {
    val webView = appWebView ?: return
    webView.post {
      try {
        webView.evaluateJavascript(
          "window.dispatchEvent(new CustomEvent('teledrive:low-memory',{detail:{level:$level}}))",
          null
        )
      } catch (_: Exception) {}
    }
  }

  override fun onDestroy() {
    mainHandler.removeCallbacks(keepAliveRunnable)
    TransferForegroundService.onTransferAction = null
    if (isFinishing) {
      TransferForegroundService.isTransferActive = false
      lazyPickedUris.clear()
      pickerExecutor.shutdownNow()
      try {
        stopService(Intent(this, TransferForegroundService::class.java))
      } catch (_: Exception) {}
    }
    super.onDestroy()
  }
}
