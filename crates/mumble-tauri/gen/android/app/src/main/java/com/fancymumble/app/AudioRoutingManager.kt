package com.fancymumble.app

import android.Manifest
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Manages Android communication audio routing (built-in mic/speaker, wired/USB
 * headsets, and Bluetooth SCO/BLE headsets) while voice chat is active.
 *
 * Without explicit `MODE_IN_COMMUNICATION` + communication-device management,
 * Android keeps Bluetooth headsets in output-only A2DP mode or fails to rebind
 * capture/playback when switching between a headset and the phone's built-in
 * microphone/speaker.
 */
class AudioRoutingManager(
    context: Context,
    private val onRouteChanged: () -> Unit,
) {
    private val appContext = context.applicationContext
    private val audioManager =
        appContext.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val mainHandler = Handler(Looper.getMainLooper())

    private var voiceActive = false
    private var lastRouteSignature: String? = null
    private var deviceCallbackRegistered = false
    private var scoReceiverRegistered = false
    private var scoStarted = false
    private var audioFocusRequest: AudioFocusRequest? = null

    private val routeUpdateRunnable = Runnable {
        if (voiceActive) {
            val changed = updateAudioRoute()
            if (changed) {
                Log.i(TAG, "Audio route changed -> $lastRouteSignature; notifying backend")
                onRouteChanged()
            }
        }
    }

    private val deviceCallback = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>) {
            if (!voiceActive) return
            if (addedDevices.any { isRelevantRouteDevice(it.type) }) {
                scheduleRouteUpdate()
            }
        }

        override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>) {
            if (!voiceActive) return
            if (removedDevices.any { isRelevantRouteDevice(it.type) }) {
                scheduleRouteUpdate()
            }
        }
    }

    private val scoReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (!voiceActive || intent == null) return
            if (intent.action == AudioManager.ACTION_SCO_AUDIO_STATE_UPDATED) {
                val state = intent.getIntExtra(
                    AudioManager.EXTRA_SCO_AUDIO_STATE,
                    AudioManager.SCO_AUDIO_STATE_ERROR
                )
                Log.d(TAG, "SCO audio state updated: $state")
                if (state == AudioManager.SCO_AUDIO_STATE_CONNECTED ||
                    state == AudioManager.SCO_AUDIO_STATE_DISCONNECTED
                ) {
                    scheduleRouteUpdate()
                }
            }
        }
    }

    fun setVoiceActive(active: Boolean) {
        val apply = Runnable {
            if (active == voiceActive) return@Runnable
            voiceActive = active
            if (active) {
                startVoiceRouting()
            } else {
                stopVoiceRouting()
            }
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            apply.run()
            return
        }
        val latch = CountDownLatch(1)
        mainHandler.post {
            try {
                apply.run()
            } finally {
                latch.countDown()
            }
        }
        runCatching { latch.await(500, TimeUnit.MILLISECONDS) }
    }

    private fun startVoiceRouting() {
        requestAudioFocus()
        audioManager.mode = AudioManager.MODE_IN_COMMUNICATION
        updateAudioRoute()
        registerCallbacks()
        Log.i(TAG, "Voice routing started (route=$lastRouteSignature)")
    }

    private fun stopVoiceRouting() {
        mainHandler.removeCallbacks(routeUpdateRunnable)
        unregisterCallbacks()

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            runCatching { audioManager.clearCommunicationDevice() }
        }
        stopLegacySco()
        @Suppress("DEPRECATION")
        audioManager.isSpeakerphoneOn = false
        audioManager.mode = AudioManager.MODE_NORMAL
        abandonAudioFocus()
        lastRouteSignature = null
        Log.i(TAG, "Voice routing stopped")
    }

    private fun scheduleRouteUpdate() {
        mainHandler.removeCallbacks(routeUpdateRunnable)
        // Debounce rapid profile transitions (e.g. Bluetooth A2DP + HFP connecting together).
        mainHandler.postDelayed(routeUpdateRunnable, ROUTE_DEBOUNCE_MS)
    }

    private fun registerCallbacks() {
        if (!deviceCallbackRegistered) {
            audioManager.registerAudioDeviceCallback(deviceCallback, mainHandler)
            deviceCallbackRegistered = true
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S && !scoReceiverRegistered) {
            val filter = IntentFilter(AudioManager.ACTION_SCO_AUDIO_STATE_UPDATED)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                appContext.registerReceiver(scoReceiver, filter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                appContext.registerReceiver(scoReceiver, filter)
            }
            scoReceiverRegistered = true
        }
    }

    private fun unregisterCallbacks() {
        if (deviceCallbackRegistered) {
            runCatching { audioManager.unregisterAudioDeviceCallback(deviceCallback) }
            deviceCallbackRegistered = false
        }
        if (scoReceiverRegistered) {
            runCatching { appContext.unregisterReceiver(scoReceiver) }
            scoReceiverRegistered = false
        }
    }

    /**
     * Evaluates connected audio devices and routes communication audio to the
     * highest-priority endpoint (Wired/USB Headset > Bluetooth Headset > Built-in Speaker).
     *
     * Returns `true` if the active route signature changed since the last evaluation.
     */
    private fun updateAudioRoute(): Boolean {
        val newSignature = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            applyApi31CommunicationRoute()
        } else {
            applyLegacyCommunicationRoute()
        }

        val previous = lastRouteSignature
        lastRouteSignature = newSignature
        return previous != null && previous != newSignature
    }

    @RequiresApi(Build.VERSION_CODES.S)
    private fun applyApi31CommunicationRoute(): String {
        val devices = audioManager.availableCommunicationDevices
        val outputs = audioManager.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        val hasWiredOutput = outputs.any { isWiredHeadsetType(it.type) }
        val wired = devices.firstOrNull { isWiredHeadsetType(it.type) }
        val bluetooth = devices.firstOrNull { isBluetoothCommType(it.type) }
        val speaker = devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }

        // If an output-only wired headphone/USB DAC is plugged in on a ROM that
        // omits it from availableCommunicationDevices, clear forced routing so
        // Android routes playback to the headphones instead of the speaker.
        if (wired == null && hasWiredOutput) {
            runCatching { audioManager.clearCommunicationDevice() }
            @Suppress("DEPRECATION")
            audioManager.isSpeakerphoneOn = false
            return "wired-fallback"
        }

        val target = wired ?: bluetooth ?: speaker

        if (target != null) {
            val current = audioManager.communicationDevice
            if (current?.id != target.id) {
                val ok = runCatching { audioManager.setCommunicationDevice(target) }
                    .getOrDefault(false)
                Log.d(TAG, "setCommunicationDevice(type=${target.type}, id=${target.id}) -> $ok")
            }
            return "${target.type}:${target.id}"
        }

        runCatching { audioManager.clearCommunicationDevice() }
        return "default"
    }

    @Suppress("DEPRECATION")
    private fun applyLegacyCommunicationRoute(): String {
        val outputs = audioManager.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        val hasWired = outputs.any { isWiredHeadsetType(it.type) }
        val hasBluetooth = hasBluetoothPermission() && outputs.any { isBluetoothCommType(it.type) }

        return when {
            hasWired -> {
                stopLegacySco()
                audioManager.isSpeakerphoneOn = false
                "wired"
            }
            hasBluetooth -> {
                audioManager.isSpeakerphoneOn = false
                if (!scoStarted) {
                    runCatching {
                        audioManager.startBluetoothSco()
                        audioManager.isBluetoothScoOn = true
                        scoStarted = true
                    }
                }
                "bluetooth"
            }
            else -> {
                stopLegacySco()
                audioManager.isSpeakerphoneOn = true
                "speaker"
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun stopLegacySco() {
        if (scoStarted) {
            runCatching {
                audioManager.isBluetoothScoOn = false
                audioManager.stopBluetoothSco()
            }
            scoStarted = false
        }
    }

    private fun hasBluetoothPermission(): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            ContextCompat.checkSelfPermission(appContext, Manifest.permission.BLUETOOTH_CONNECT) ==
                PackageManager.PERMISSION_GRANTED
        } else {
            true
        }
    }

    private fun requestAudioFocus() {
        val attrs = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
            .build()

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                .setAudioAttributes(attrs)
                .setAcceptsDelayedFocusGain(true)
                .build()
            audioFocusRequest = req
            audioManager.requestAudioFocus(req)
        } else {
            @Suppress("DEPRECATION")
            audioManager.requestAudioFocus(
                null,
                AudioManager.STREAM_VOICE_CALL,
                AudioManager.AUDIOFOCUS_GAIN_TRANSIENT
            )
        }
    }

    private fun abandonAudioFocus() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            audioFocusRequest?.let { audioManager.abandonAudioFocusRequest(it) }
            audioFocusRequest = null
        } else {
            @Suppress("DEPRECATION")
            audioManager.abandonAudioFocus(null)
        }
    }

    companion object {
        private const val TAG = "AudioRoutingManager"
        private const val ROUTE_DEBOUNCE_MS = 180L

        private fun isWiredHeadsetType(type: Int): Boolean {
            return type == AudioDeviceInfo.TYPE_WIRED_HEADSET ||
                type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES ||
                type == AudioDeviceInfo.TYPE_USB_HEADSET ||
                type == AudioDeviceInfo.TYPE_USB_DEVICE
        }

        private fun isBluetoothCommType(type: Int): Boolean {
            return type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO ||
                (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                    (type == AudioDeviceInfo.TYPE_BLE_HEADSET ||
                        type == AudioDeviceInfo.TYPE_BLE_SPEAKER ||
                        type == AudioDeviceInfo.TYPE_HEARING_AID))
        }

        private fun isRelevantRouteDevice(type: Int): Boolean {
            return isWiredHeadsetType(type) ||
                isBluetoothCommType(type) ||
                type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP ||
                type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER ||
                type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE ||
                type == AudioDeviceInfo.TYPE_BUILTIN_MIC
        }
    }
}
