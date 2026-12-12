package org.aprsdroid.app;

import java.util.ArrayDeque;
import java.util.Arrays;

/** AX.25 over 300 baud HF packet audio at 1600/1800 Hz. */
final class Afsk300Modem {
    static final int SAMPLE_RATE = 48000;
    private static final int BAUD = 300;
    private static final int SYMBOL = SAMPLE_RATE / BAUD;
    private static final int MARK = 1600, SPACE = 1800;
    private static final int CYCLE = SAMPLE_RATE / 200;
    private static final int PHASES = 16;
    private static final int FLAG = 0x7e;
    private static final int MAX_FRAME = 512;
    private static final int MIN_FRAME = 16;
    private static final double[][] COEFFICIENTS = coefficients();

    private final short[] history = new short[SYMBOL];
    private final double[] correlation = new double[4];
    private final Decoder[] decoders = new Decoder[PHASES];
    private final ArrayDeque<byte[]> frames = new ArrayDeque<>();
    private int historyIndex, phase, delayedPhase, symbolClock, samplesSeen;
    private long sampleNumber, lastFrameAt;
    private byte[] lastFrame;

    Afsk300Modem() {
        reset();
    }

    void reset() {
        Arrays.fill(history, (short) 0);
        Arrays.fill(correlation, 0);
        for (int i = 0; i < PHASES; i++) decoders[i] = new Decoder();
        historyIndex = phase = symbolClock = samplesSeen = 0;
        delayedPhase = CYCLE - SYMBOL;
        sampleNumber = 0;
        lastFrame = null;
        frames.clear();
    }

    void receive(short[] pcm) {
        for (short sample : pcm) {
            short old = history[historyIndex];
            history[historyIndex] = sample;
            for (int i = 0; i < 4; i++)
                correlation[i] += sample * COEFFICIENTS[i][phase] - old * COEFFICIENTS[i][delayedPhase];
            if (++historyIndex == SYMBOL) historyIndex = 0;
            if (++phase == CYCLE) phase = 0;
            if (++delayedPhase == CYCLE) delayedPhase = 0;
            if (samplesSeen < SYMBOL) samplesSeen++;
            sampleNumber++;

            // Independent symbol phases keep acquisition independent of Android buffer boundaries.
            if (samplesSeen == SYMBOL && symbolClock % (SYMBOL / PHASES) == 0) {
                double markEnergy = correlation[0] * correlation[0] + correlation[1] * correlation[1];
                double spaceEnergy = correlation[2] * correlation[2] + correlation[3] * correlation[3];
                byte[] frame = decoders[symbolClock / (SYMBOL / PHASES)].symbol(markEnergy >= spaceEnergy);
                if (frame != null && (sampleNumber - lastFrameAt > 2 * SYMBOL
                        || !Arrays.equals(lastFrame, frame))) {
                    frames.add(frame);
                    lastFrame = frame;
                    lastFrameAt = sampleNumber;
                }
            }
            if (++symbolClock == SYMBOL) symbolClock = 0;
        }
    }

    byte[] nextPacket() {
        return frames.poll();
    }

    static short[] encode(byte[] frame, int preambleMillis) {
        if (frame.length < MIN_FRAME || frame.length > MAX_FRAME)
            throw new IllegalArgumentException("Invalid AX.25 frame length");
        int flags = Math.max(5, (Math.max(0, Math.min(preambleMillis, 3000)) * BAUD + 7999) / 8000);
        Encoder encoder = new Encoder((flags + 3) * 8 + (frame.length + 2) * 10);
        for (int i = 0; i < flags; i++) encoder.writeByte(FLAG, false);
        int crc = 0xffff;
        for (byte value : frame) {
            encoder.writeByte(value & 0xff, true);
            crc = updateCrc(crc, value & 0xff);
        }
        crc ^= 0xffff;
        encoder.writeByte(crc & 0xff, true);
        encoder.writeByte(crc >> 8, true);
        for (int i = 0; i < 3; i++) encoder.writeByte(FLAG, false);
        return Arrays.copyOf(encoder.pcm, encoder.position + SAMPLE_RATE / 25);
    }

    private static double[][] coefficients() {
        double[][] table = new double[5][CYCLE];
        for (int i = 0; i < CYCLE; i++) {
            double angle = 2 * Math.PI * i / SAMPLE_RATE;
            table[0][i] = Math.cos(MARK * angle);
            table[1][i] = Math.sin(MARK * angle);
            table[2][i] = Math.cos(SPACE * angle);
            table[3][i] = Math.sin(SPACE * angle);
            table[4][i] = Math.sin(200 * angle);
        }
        return table;
    }

    private static int updateCrc(int crc, int value) {
        crc ^= value;
        for (int i = 0; i < 8; i++)
            crc = (crc >>> 1) ^ ((crc & 1) != 0 ? 0x8408 : 0);
        return crc;
    }

    private static final class Encoder {
        final short[] pcm;
        int position, phase, ones;
        boolean mark = true;

        Encoder(int capacity) {
            pcm = new short[capacity * SYMBOL];
        }

        void writeByte(int value, boolean stuff) {
            for (int i = 0; i < 8; i++) {
                boolean one = (value & (1 << i)) != 0;
                writeBit(one);
                if (!stuff || !one) {
                    ones = 0;
                } else if (++ones == 5) {
                    writeBit(false);
                    ones = 0;
                }
            }
        }

        void writeBit(boolean one) {
            if (!one) mark = !mark;
            int step = (mark ? MARK : SPACE) / 200;
            for (int i = 0; i < SYMBOL; i++) {
                pcm[position++] = (short) (COEFFICIENTS[4][phase] * 23000);
                phase = (phase + step) % CYCLE;
            }
        }
    }

    private static final class Decoder {
        private final byte[] bits = new byte[(MAX_FRAME + 2) * 10 + 8];
        private int shift, length;
        private boolean mark, synchronizedToFlag;

        byte[] symbol(boolean nextMark) {
            int bit = nextMark == mark ? 1 : 0;
            mark = nextMark;
            shift = ((shift << 1) | bit) & 0xff;
            if (synchronizedToFlag) {
                if (length == bits.length) synchronizedToFlag = false;
                else bits[length++] = (byte) bit;
            }
            if (shift != FLAG) return null;
            byte[] packet = synchronizedToFlag && length > 8 ? unpack(length - 8) : null;
            synchronizedToFlag = true;
            length = 0;
            return packet;
        }

        private byte[] unpack(int length) {
            byte[] bytes = new byte[MAX_FRAME + 2];
            int ones = 0, size = 0, width = 0, value = 0, crc = 0xffff;
            for (int i = 0; i < length; i++) {
                int bit = bits[i];
                if (ones == 5) {
                    if (bit != 0) return null;
                    ones = 0;
                    continue;
                }
                ones = bit != 0 ? ones + 1 : 0;
                value |= bit << width;
                if (++width == 8) {
                    if (size == bytes.length) return null;
                    bytes[size++] = (byte) value;
                    crc = updateCrc(crc, value);
                    value = width = 0;
                }
            }
            return width == 0 && size >= MIN_FRAME + 2 && crc == 0xf0b8
                    ? Arrays.copyOf(bytes, size - 2) : null;
        }
    }
}
