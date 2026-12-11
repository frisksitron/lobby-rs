package io.github.frisksitron.lobby.mobile

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Person
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import io.github.frisksitron.lobby.shared.R

/**
 * Keeps Lobby's Voice call alive when the screen locks or the user switches apps, using Android
 * 12+ `Notification.CallStyle` for an ongoing-call chip in the status bar with Mute / Leave actions.
 */
class VoiceForegroundService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_TOGGLE_MUTE -> {
                onToggleMuteAction?.invoke()
                return START_NOT_STICKY
            }

            ACTION_LEAVE_VOICE -> {
                onLeaveVoiceAction?.invoke()
                stopSelfCleanly()
                return START_NOT_STICKY
            }

            ACTION_STOP -> {
                stopSelfCleanly()
                return START_NOT_STICKY
            }
        }

        val hasMic = checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
        if (!hasMic) {
            stopSelfCleanly()
            return START_NOT_STICKY
        }

        val lobbyName = intent?.getStringExtra(EXTRA_LOBBY_NAME).orEmpty().ifBlank { "Lobby" }
        val statusText = intent?.getStringExtra(EXTRA_STATUS_TEXT).orEmpty().ifBlank { "In Voice" }
        val muted = intent?.getBooleanExtra(EXTRA_MUTED, false) ?: false

        ensureChannel()
        val notification = buildNotification(lobbyName, statusText, muted)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE or
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
        return START_NOT_STICKY
    }

    private fun stopSelfCleanly() {
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun ensureChannel() {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        if (manager.getNotificationChannel(CHANNEL_ID) != null) return
        val channel = NotificationChannel(
            CHANNEL_ID,
            "Voice calls",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Shown while you are in Lobby Voice"
            setSound(null, null)
            enableVibration(false)
        }
        manager.createNotificationChannel(channel)
    }

    private fun buildNotification(
        lobbyName: String,
        statusText: String,
        muted: Boolean,
    ): Notification {
        val launchIntent = packageManager.getLaunchIntentForPackage(packageName)?.apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val contentPending = launchIntent?.let {
            PendingIntent.getActivity(
                this,
                0,
                it,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        }

        val muteIntent = Intent(this, VoiceForegroundService::class.java).apply {
            action = ACTION_TOGGLE_MUTE
        }
        val mutePending = PendingIntent.getService(
            this,
            1,
            muteIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        val leaveIntent = Intent(this, VoiceForegroundService::class.java).apply {
            action = ACTION_LEAVE_VOICE
        }
        val leavePending = PendingIntent.getService(
            this,
            2,
            leaveIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        val builder = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_lobby)
            .setColor(0xFF58359D.toInt())
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_CALL)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val caller = Person.Builder()
                .setName("$lobbyName · Voice")
                .setImportant(true)
                .build()
            builder
                .setStyle(Notification.CallStyle.forOngoingCall(caller, leavePending))
                .setContentText(statusText)
                .addAction(
                    Notification.Action.Builder(
                        null,
                        if (muted) "Unmute" else "Mute",
                        mutePending,
                    ).build(),
                )
        } else {
            builder
                .setContentTitle("$lobbyName · Voice")
                .setContentText(statusText)
                .addAction(
                    Notification.Action.Builder(
                        null,
                        if (muted) "Unmute" else "Mute",
                        mutePending,
                    ).build(),
                )
                .addAction(
                    Notification.Action.Builder(
                        null,
                        "Leave",
                        leavePending,
                    ).build(),
                )
        }

        if (contentPending != null) {
            builder.setContentIntent(contentPending)
        }
        return builder.build()
    }

    companion object {
        private const val CHANNEL_ID = "lobby_voice"
        private const val NOTIFICATION_ID = 4201
        private const val ACTION_START_OR_UPDATE = "io.github.frisksitron.lobby.VOICE_SYNC"
        private const val ACTION_STOP = "io.github.frisksitron.lobby.VOICE_STOP"
        private const val ACTION_TOGGLE_MUTE = "io.github.frisksitron.lobby.VOICE_MUTE"
        private const val ACTION_LEAVE_VOICE = "io.github.frisksitron.lobby.VOICE_LEAVE"
        private const val EXTRA_LOBBY_NAME = "lobby_name"
        private const val EXTRA_STATUS_TEXT = "status_text"
        private const val EXTRA_MUTED = "muted"

        @Volatile
        internal var onToggleMuteAction: (() -> Unit)? = null

        @Volatile
        internal var onLeaveVoiceAction: (() -> Unit)? = null

        internal fun startOrUpdate(
            context: Context,
            lobbyName: String,
            statusText: String,
            muted: Boolean,
        ) {
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_START_OR_UPDATE
                putExtra(EXTRA_LOBBY_NAME, lobbyName)
                putExtra(EXTRA_STATUS_TEXT, statusText)
                putExtra(EXTRA_MUTED, muted)
            }
            context.startForegroundService(intent)
        }

        internal fun stop(context: Context) {
            val intent = Intent(context, VoiceForegroundService::class.java).apply {
                action = ACTION_STOP
            }
            runCatching { context.stopService(intent) }
        }
    }
}
