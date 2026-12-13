package io.github.frisksitron.lobby.android

import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.AnimatorSet
import android.animation.ObjectAnimator
import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import android.view.View
import android.view.animation.PathInterpolator
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.core.splashscreen.SplashScreenViewProvider
import androidx.lifecycle.ViewModelProvider
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import io.github.frisksitron.lobby.mobile.LobbyAndroid
import io.github.frisksitron.lobby.mobile.model.LobbyAppModel
import io.github.frisksitron.lobby.mobile.ui.LobbyApp

class MainActivity : ComponentActivity() {
    private var appModel: LobbyAppModel? = null
    private var pendingPermissionCallback: ((Map<String, Boolean>) -> Unit)? = null

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) { results ->
        val cb = pendingPermissionCallback
        pendingPermissionCallback = null
        cb?.invoke(results)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        val splashScreen = installSplashScreen()
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        LobbyAndroid.init(
            context = applicationContext,
            allowHttp = BuildConfig.DEBUG,
            pushRelayUrl = BuildConfig.PUSH_RELAY_URL,
        )
        initFcmTokenIfConfigured()
        LobbyAndroid.registerPermissionRequester { permissions, onResult ->
            pendingPermissionCallback = onResult
            permissionLauncher.launch(permissions)
        }
        captureIntent(intent)
        val model = ViewModelProvider(this)[LobbyAppModel::class.java]
        appModel = model
        splashScreen.setKeepOnScreenCondition { !model.startupReady.value }
        splashScreen.setOnExitAnimationListener { splashViewProvider ->
            animateSplashExit(splashViewProvider)
        }
        setContent {
            LobbyApp(model = model)
        }
    }

    private fun animateSplashExit(splashViewProvider: SplashScreenViewProvider) {
        val splashView = splashViewProvider.view
        val iconView = runCatching { splashViewProvider.iconView }.getOrNull()
        val interpolator = PathInterpolator(0.2f, 0f, 0f, 1f)

        val animators = mutableListOf<Animator>(
            ObjectAnimator.ofFloat(splashView, View.ALPHA, 1f, 0f).apply {
                duration = 220L
                this.interpolator = interpolator
            },
        )
        if (iconView != null) {
            animators += ObjectAnimator.ofFloat(iconView, View.SCALE_X, 1f, 1.08f).apply {
                duration = 200L
                this.interpolator = interpolator
            }
            animators += ObjectAnimator.ofFloat(iconView, View.SCALE_Y, 1f, 1.08f).apply {
                duration = 200L
                this.interpolator = interpolator
            }
            animators += ObjectAnimator.ofFloat(iconView, View.ALPHA, 1f, 0f).apply {
                duration = 180L
                this.interpolator = interpolator
            }
        }

        AnimatorSet().apply {
            playTogether(animators)
            addListener(
                object : AnimatorListenerAdapter() {
                    override fun onAnimationEnd(animation: Animator) {
                        splashViewProvider.remove()
                    }
                },
            )
            start()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        captureIntent(intent)
    }

    override fun onStart() {
        super.onStart()
        LobbyAndroid.setForeground(true)
        appModel?.onAppForegrounded()
    }

    override fun onStop() {
        LobbyAndroid.setForeground(false)
        super.onStop()
    }

    override fun onDestroy() {
        LobbyAndroid.registerPermissionRequester(null)
        super.onDestroy()
    }

    private fun captureIntent(intent: Intent?) {
        if (intent == null) return
        if (intent.action == Intent.ACTION_SEND && intent.type == "text/plain") {
            val text = intent.getStringExtra(Intent.EXTRA_TEXT)
            if (!text.isNullOrBlank()) {
                LobbyAndroid.setPendingShareText(text)
            }
        }
        val openOrigin = intent.getStringExtra(LobbyAndroid.EXTRA_LOBBY_ORIGIN)
        if (!openOrigin.isNullOrBlank()) {
            LobbyAndroid.setPendingOpenLobbyOrigin(openOrigin)
        }
        if (intent.action == Intent.ACTION_VIEW) {
            val data = intent.data
            if (data != null && data.scheme.equals("lobby", ignoreCase = true)) {
                val host = data.host?.trim().orEmpty()
                if (host.isNotEmpty()) {
                    val port = if (data.port > 0) ":${data.port}" else ""
                    LobbyAndroid.setPendingOpenLobbyOrigin("https://$host$port")
                }
            }
        }
    }

    private fun initFcmTokenIfConfigured() {
        runCatching {
            if (FirebaseApp.getApps(applicationContext).isEmpty()) return
            FirebaseMessaging.getInstance().token.addOnSuccessListener { token ->
                if (!token.isNullOrBlank()) {
                    LobbyAndroid.setPushToken(token)
                }
            }
        }
    }
}
