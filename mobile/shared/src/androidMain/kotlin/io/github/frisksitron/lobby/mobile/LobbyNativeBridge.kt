package io.github.frisksitron.lobby.mobile

import android.content.Context

internal object LobbyNativeBridge {
    init {
        System.loadLibrary("lobby_ffi")
    }

    @JvmStatic
    external fun initAndroidContext(context: Context)
}
