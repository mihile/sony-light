package com.sonylight.app

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioManager
import androidx.annotation.RequiresApi

internal object Xm4Live {
    @RequiresApi(33)
    fun connected(context: Context?, buds: List<BluetoothDevice>): Boolean {
        // The output route can be available before the LE profile proxy binds.
        return runCatching { buds.any { EarbudLinkReceiver.leConnected(it) } }.getOrDefault(false) ||
            (context != null && runCatching { routed(context, buds) }.getOrDefault(false))
    }

    fun matchesRoute(type: Int, address: String, buds: List<String>): Boolean =
        type == AudioDeviceInfo.TYPE_BLE_HEADSET && address.isNotBlank() &&
            buds.any { it.equals(address, ignoreCase = true) }

    @RequiresApi(33)
    @SuppressLint("MissingPermission")
    fun routed(context: Context, buds: List<BluetoothDevice>): Boolean {
        val media = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()
        val addresses = buds.map { it.address }
        return context.getSystemService(AudioManager::class.java).getAudioDevicesForAttributes(media)
            .any { matchesRoute(it.type, it.address, addresses) }
    }
}
