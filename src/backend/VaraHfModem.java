package org.aprsdroid.app;

import android.media.MediaRecorder;

import java.io.IOException;

final class VaraHfModem {
    static final int AUDIO_SOURCE = MediaRecorder.AudioSource.VOICE_RECOGNITION;

    static {
        System.loadLibrary("aprsdroid_vara_hf");
    }

    static native long create() throws IOException;
    static native void destroy(long receiver);
    static native void reset(long receiver);
    static native void receive(long receiver, short[] pcm);
    static native byte[] nextPacket(long receiver);
    static native short[] encode(byte[] ax25) throws IOException;

    private VaraHfModem() {}
}
