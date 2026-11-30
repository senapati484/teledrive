package com.teledrive.app

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.Settings
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat

class MainActivity : TauriActivity() {
  companion object {
    private const val NOTIFICATION_PERMISSION_REQUEST_CODE = 1001
    private const val STORAGE_PERMISSION_REQUEST_CODE = 1002
  }

  private var appWebView: WebView? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    setupNotificationChannels()
    requestNotificationPermission()
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    appWebView = webView
    webView.addJavascriptInterface(AndroidStorageBridge(), "TeleDriveAndroidStorage")
  }

  override fun onResume() {
    super.onResume()
    dispatchStoragePermissionState()
  }

  override fun onRequestPermissionsResult(
    requestCode: Int,
    permissions: Array<out String>,
    grantResults: IntArray
  ) {
    super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    if (requestCode == STORAGE_PERMISSION_REQUEST_CODE) {
      dispatchStoragePermissionState()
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
        ActivityCompat.requestPermissions(
          this,
          arrayOf(Manifest.permission.POST_NOTIFICATIONS),
          NOTIFICATION_PERMISSION_REQUEST_CODE
        )
      }
    }
  }

  override fun onPause() {
    super.onPause()
    // Resume timers so background tasks and long transfers continue processing
    try {
      android.webkit.WebView(this).resumeTimers()
    } catch (_: Exception) {}
  }
}
