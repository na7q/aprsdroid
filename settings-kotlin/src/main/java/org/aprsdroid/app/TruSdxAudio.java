package org.aprsdroid.app;

import java.util.Arrays;

/** truSDX CAT audio uses unsigned samples, with ';' reserved for CAT framing. */
final class TruSdxAudio {
    static final int BAUD = 115200;
    static final int BITS_8N1 = 10, BITS_8N2 = 11;
    private static final int RX_RATE = 7812;
    private static final int PCM_RATE = Afsk300Modem.SAMPLE_RATE;
    private static final int END = ';';
    private static final int MAX_CAT_REPLY = 64;

    private final StringBuilder command = new StringBuilder();
    private boolean streaming;
    private int previous;
    private int phase;
    private boolean hasPrevious;

    interface Receiver {
        void audio(short[] samples);
        void cat(String reply);
    }

    void reset() {
        command.setLength(0);
        streaming = false;
        hasPrevious = false;
        phase = 0;
    }

    void receive(byte[] bytes, int length, Receiver receiver) {
        short[] pcm = new short[(length + command.length()) * 7];
        int used = 0;
        for (int i = 0; i < length; i++) {
            int value = bytes[i] & 0xff;
            if (value == END) {
                if (!streaming && command.length() > 0) receiver.cat(command.toString());
                streaming = false;
                command.setLength(0);
                continue;
            }
            if (!streaming) {
                if (command.length() == 0 && !(value >= 'A' && value <= 'Z') && value != '?') {
                    // Some firmware resumes RX without repeating the US marker.
                    streaming = true;
                } else {
                    if (command.length() < MAX_CAT_REPLY) {
                        command.append((char) value);
                        if (command.length() == 2 && command.charAt(0) == 'U' && command.charAt(1) == 'S') {
                            streaming = true;
                            command.setLength(0);
                        }
                        continue;
                    }
                    // A continuing unmarked RX stream can begin with an ASCII-valued sample.
                    for (int n = 0; n < command.length(); n++) used = appendPcm(command.charAt(n), pcm, used);
                    command.setLength(0);
                    streaming = true;
                }
            }
            used = appendPcm(value, pcm, used);
        }
        if (used > 0) receiver.audio(Arrays.copyOf(pcm, used));
    }

    private int appendPcm(int value, short[] pcm, int used) {
        int current = (value - 128) << 8;
        if (!hasPrevious) {
            previous = current;
            hasPrevious = true;
        }
        while (phase < PCM_RATE) {
            pcm[used++] = (short) (previous + (long) (current - previous) * phase / PCM_RATE);
            phase += RX_RATE;
        }
        phase -= PCM_RATE;
        previous = current;
        return used;
    }

    static byte[] transmit(short[] pcm, int bitsPerByte) {
        int length = (int) ((long) pcm.length * BAUD / (PCM_RATE * bitsPerByte));
        byte[] bytes = new byte[length];
        for (int i = 0; i < length; i++) {
            long position = (long) i * PCM_RATE * bitsPerByte;
            int index = (int) (position / BAUD);
            int fraction = (int) (position % BAUD);
            int a = pcm[index];
            int b = pcm[Math.min(index + 1, pcm.length - 1)];
            int sample = a + (int) ((long) (b - a) * fraction / BAUD);
            int value = 128 + (sample >> 9);
            bytes[i] = (byte) (value == END ? END + 1 : value);
        }
        return bytes;
    }
}
