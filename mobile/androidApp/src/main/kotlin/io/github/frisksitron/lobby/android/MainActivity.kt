package io.github.frisksitron.lobby.android

import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import io.github.frisksitron.lobby.mobile.LobbyAndroid
import io.github.frisksitron.lobby.mobile.ui.LobbyApp

class MainActivity : ComponentActivity() {
    private var pendingPermissionCallback: ((Map<String, Boolean>) -> Unit)? = null

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) { results ->
        val cb = pendingPermissionCallback
        pendingPermissionCallback = null
        cb?.invoke(results)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        LobbyAndroid.init(applicationContext)
        LobbyAndroid.registerPermissionRequester { permissions, onResult ->
            pendingPermissionCallback = onResult
            permissionLauncher.launch(permissions)
        }
        setContent {
            LobbyApp()
        }
    }

    override fun onDestroy() {
        LobbyAndroid.registerPermissionRequester(null)
        super.onDestroy()
    }
}
