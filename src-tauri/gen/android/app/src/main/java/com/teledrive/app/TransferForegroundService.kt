package com.teledrive.app

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.BitmapFactory
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat

/**
 * Keeps Android CPU/Wi-Fi awake and surfaces active upload, download, and backup
 * progress in the system notification shade so transfers survive app switching
 * and screen lock.
 */
class TransferForegroundService : Service() {
  companion object {
    const val CHANNEL_TRANSFERS = "teledrive_transfers"
    const val CHANNEL_ALERTS = "teledrive_alerts"
    const val NOTIFICATION_ID = 4101
    const val COMPLETION_NOTIFICATION_ID = 4102

    const val ACTION_UPDATE_STATE = "com.teledrive.app.action.UPDATE_TRANSFER_STATE"
    const val ACTION_STOP = "com.teledrive.app.action.STOP_TRANSFER_SERVICE"
    const val ACTION_PAUSE = "com.teledrive.app.action.PAUSE_TRANSFERS"
    const val ACTION_RESUME = "com.teledrive.app.action.RESUME_TRANSFERS"
    const val ACTION_CANCEL = "com.teledrive.app.action.CANCEL_TRANSFERS"

    const val EXTRA_TITLE = "title"
    const val EXTRA_BODY = "body"
    const val EXTRA_PROGRESS = "progress"
    const val EXTRA_INDETERMINATE = "indeterminate"
    const val EXTRA_KIND = "kind"

    private const val WAKELOCK_TIMEOUT_MS = 6L * 60L * 60L * 1000L

    @Volatile
    var isTransferActive: Boolean = false

    @Volatile
    var isAppForeground: Boolean = true

    @Volatile
    var onTransferAction: ((String) -> Unit)? = null

    fun cancelCompletionNotification(context: Context) {
      val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
      manager?.cancel(COMPLETION_NOTIFICATION_ID)
    }

    fun postCompletionNotification(context: Context, title: String, body: String) {
      if (title.isBlank()) return
      val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
      val largeIcon = try {
        BitmapFactory.decodeResource(context.resources, R.drawable.ic_notification_logo)
      } catch (_: Exception) {
        null
      }
      val notification = NotificationCompat.Builder(context, CHANNEL_ALERTS)
        .setSmallIcon(R.drawable.ic_stat_teledrive)
        .apply {
          if (largeIcon != null) setLargeIcon(largeIcon)
        }
        .setContentTitle(title)
        .apply {
          if (body.isNotBlank()) {
            setContentText(body)
            setStyle(NotificationCompat.BigTextStyle().bigText(body))
          }
        }
        .setAutoCancel(true)
        .setPriority(NotificationCompat.PRIORITY_DEFAULT)
        .setContentIntent(createLaunchPendingIntent(context))
        .build()

      try {
        manager.notify(COMPLETION_NOTIFICATION_ID, notification)
      } catch (_: SecurityException) {
        // POST_NOTIFICATIONS denied on Android 13+; ignore silently
      } catch (_: Exception) {}
    }

    private fun createLaunchPendingIntent(context: Context): PendingIntent {
      val launchIntent = Intent(context, MainActivity::class.java).apply {
        flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
      }
      val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
      } else {
        PendingIntent.FLAG_UPDATE_CURRENT
      }
      return PendingIntent.getActivity(context, 0, launchIntent, flags)
    }
  }

  private var wakeLock: PowerManager.WakeLock? = null
  private var wifiLock: WifiManager.WifiLock? = null
  private var hasStartedForeground = false

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    when (intent?.action) {
      ACTION_STOP -> {
        stopForegroundServiceInternal()
        return START_NOT_STICKY
      }
      ACTION_PAUSE -> {
        onTransferAction?.invoke("pause")
        return START_NOT_STICKY
      }
      ACTION_RESUME -> {
        onTransferAction?.invoke("resume")
        return START_NOT_STICKY
      }
      ACTION_CANCEL -> {
        val handler = onTransferAction
        if (handler != null) {
          handler.invoke("cancel")
        } else {
          stopForegroundServiceInternal()
        }
        return START_NOT_STICKY
      }
    }

    val title = intent?.getStringExtra(EXTRA_TITLE)?.takeIf { it.isNotBlank() }
      ?: getString(R.string.app_name)
    val body = intent?.getStringExtra(EXTRA_BODY).orEmpty()
    val progress = (intent?.getIntExtra(EXTRA_PROGRESS, 0) ?: 0).coerceIn(0, 100)
    val indeterminate = intent?.getBooleanExtra(EXTRA_INDETERMINATE, true) ?: true
    val kind = intent?.getStringExtra(EXTRA_KIND).orEmpty()

    isTransferActive = true
    ensureLocksAcquired()

    val notification = buildProgressNotification(
      title = title,
      body = body,
      progress = progress,
      indeterminate = indeterminate,
      kind = kind
    )

    if (!hasStartedForeground) {
      promoteToForeground(notification)
      hasStartedForeground = true
    } else {
      val manager = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
      try {
        manager?.notify(NOTIFICATION_ID, notification)
      } catch (_: Exception) {
        promoteToForeground(notification)
      }
    }

    return START_NOT_STICKY
  }

  override fun onTaskRemoved(rootIntent: Intent?) {
    if (isTransferActive) {
      postCompletionNotification(
        applicationContext,
        "Transfer paused",
        "App closed mid-transfer. Tap TeleDrive to check progress or resume."
      )
    }
    stopForegroundServiceInternal()
    super.onTaskRemoved(rootIntent)
  }

  override fun onDestroy() {
    isTransferActive = false
    hasStartedForeground = false
    releaseLocks()
    super.onDestroy()
  }

  private fun promoteToForeground(notification: Notification) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      startForeground(
        NOTIFICATION_ID,
        notification,
        ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
      )
    } else {
      startForeground(NOTIFICATION_ID, notification)
    }
  }

  private fun stopForegroundServiceInternal() {
    isTransferActive = false
    hasStartedForeground = false
    releaseLocks()
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
      stopForeground(STOP_FOREGROUND_REMOVE)
    } else {
      @Suppress("DEPRECATION")
      stopForeground(true)
    }
    stopSelf()
  }

  private fun buildProgressNotification(
    title: String,
    body: String,
    progress: Int,
    indeterminate: Boolean,
    kind: String
  ): Notification {
    val smallIcon = when (kind) {
      "upload", "backup" -> android.R.drawable.stat_sys_upload
      "download" -> android.R.drawable.stat_sys_download
      else -> android.R.drawable.stat_notify_sync
    }
    val largeIcon = try {
      BitmapFactory.decodeResource(resources, R.drawable.ic_notification_logo)
    } catch (_: Exception) {
      null
    }

    val piFlags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    } else {
      PendingIntent.FLAG_UPDATE_CURRENT
    }
    val pausePi = PendingIntent.getService(
      this,
      1,
      Intent(this, TransferForegroundService::class.java).apply { action = ACTION_PAUSE },
      piFlags
    )
    val cancelPi = PendingIntent.getService(
      this,
      2,
      Intent(this, TransferForegroundService::class.java).apply { action = ACTION_CANCEL },
      piFlags
    )

    return NotificationCompat.Builder(this, CHANNEL_TRANSFERS)
      .setSmallIcon(smallIcon)
      .apply {
        if (largeIcon != null) setLargeIcon(largeIcon)
      }
      .setContentTitle(title)
      .apply {
        if (body.isNotBlank()) {
          setContentText(body)
          setStyle(NotificationCompat.BigTextStyle().bigText(body))
        }
      }
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setSilent(true)
      .setCategory(NotificationCompat.CATEGORY_PROGRESS)
      .setPriority(NotificationCompat.PRIORITY_LOW)
      .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
      .setProgress(100, progress, indeterminate)
      .addAction(0, "Pause", pausePi)
      .addAction(0, "Cancel", cancelPi)
      .setContentIntent(createLaunchPendingIntent(this))
      .build()
  }

  private fun ensureLocksAcquired() {
    try {
      if (wakeLock == null) {
        val powerManager = applicationContext.getSystemService(Context.POWER_SERVICE) as? PowerManager
        wakeLock = powerManager?.newWakeLock(
          PowerManager.PARTIAL_WAKE_LOCK,
          "TeleDrive:TransferWakeLock"
        )?.apply {
          setReferenceCounted(false)
        }
      }
      wakeLock?.let { lock ->
        if (!lock.isHeld) {
          lock.acquire(WAKELOCK_TIMEOUT_MS)
        }
      }
    } catch (_: Exception) {}

    try {
      if (wifiLock == null) {
        val wifiManager = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
          WifiManager.WIFI_MODE_FULL_LOW_LATENCY
        } else {
          @Suppress("DEPRECATION")
          WifiManager.WIFI_MODE_FULL_HIGH_PERF
        }
        wifiLock = wifiManager?.createWifiLock(mode, "TeleDrive:TransferWifiLock")?.apply {
          setReferenceCounted(false)
        }
      }
      wifiLock?.let { lock ->
        if (!lock.isHeld) {
          lock.acquire()
        }
      }
    } catch (_: Exception) {}
  }

  private fun releaseLocks() {
    try {
      wakeLock?.let { lock ->
        if (lock.isHeld) lock.release()
      }
    } catch (_: Exception) {}
    wakeLock = null

    try {
      wifiLock?.let { lock ->
        if (lock.isHeld) lock.release()
      }
    } catch (_: Exception) {}
    wifiLock = null
  }
}
