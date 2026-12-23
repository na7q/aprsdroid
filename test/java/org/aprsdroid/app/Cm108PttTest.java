package org.aprsdroid.app;

import org.junit.Test;

import static org.junit.Assert.assertArrayEquals;

public class Cm108PttTest {
    @Test
    public void drivesOnlyGpioThreeAndReleasesItLow() {
        assertArrayEquals(new byte[]{0, 4, 4, 0}, DigiRigKt.cm108GpioReport(true));
        assertArrayEquals(new byte[]{0, 0, 4, 0}, DigiRigKt.cm108GpioReport(false));
    }
}
