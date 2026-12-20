package org.aprsdroid.app;

import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.os.Build;

final class AfskAudioRoutes {
    private AfskAudioRoutes() {}

    static int inputSource(boolean bluetooth) {
        return bluetooth ? MediaRecorder.AudioSource.VOICE_COMMUNICATION
                : MediaRecorder.AudioSource.VOICE_RECOGNITION;
    }

    static int fallbackInputSource() {
        return MediaRecorder.AudioSource.MIC;
    }

    static boolean preferUsb(AudioManager manager, AudioTrack track) {
        if (Build.VERSION.SDK_INT < 23) return false;
        AudioDeviceInfo device = usbDevice(manager, AudioManager.GET_DEVICES_OUTPUTS);
        return device != null && track.setPreferredDevice(device);
    }

    static boolean preferUsb(AudioManager manager, AudioRecord recorder) {
        if (Build.VERSION.SDK_INT < 23) return false;
        AudioDeviceInfo device = usbDevice(manager, AudioManager.GET_DEVICES_INPUTS);
        return device != null && recorder.setPreferredDevice(device);
    }

    static boolean hasUsbOutput(AudioManager manager) {
        return Build.VERSION.SDK_INT >= 23 && usbDevice(manager, AudioManager.GET_DEVICES_OUTPUTS) != null;
    }

    private static AudioDeviceInfo usbDevice(AudioManager manager, int direction) {
        AudioDeviceInfo selected = null;
        for (AudioDeviceInfo device : manager.getDevices(direction)) {
            int type = device.getType();
            if (type != AudioDeviceInfo.TYPE_USB_DEVICE && type != AudioDeviceInfo.TYPE_USB_HEADSET
                    && type != AudioDeviceInfo.TYPE_USB_ACCESSORY) continue;
            if (selected != null) return null;
            selected = device;
        }
        return selected;
    }

    static String input(AudioRecord recorder) {
        return Build.VERSION.SDK_INT >= 24 ? describe(recorder.getRoutedDevice()) : "unavailable";
    }

    static String output(AudioTrack track) {
        return Build.VERSION.SDK_INT >= 24 ? describe(track.getRoutedDevice()) : "unavailable";
    }

    private static String describe(AudioDeviceInfo device) {
        return device == null ? "unavailable" : device.getProductName() + " (type " + device.getType() + ")";
    }
}
