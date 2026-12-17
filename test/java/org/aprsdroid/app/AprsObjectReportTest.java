package org.aprsdroid.app;

import org.junit.Test;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;

public class AprsObjectReportTest {
    @Test
    public void createsLiveObjectWithPaddedNameAndUtcTimestamp() {
        assertEquals(";FIELD DAY*011234z4930.00N/12315.00WoClub event",
            AprsObjectReport.INSTANCE.encode("FIELD DAY", 49.5, -123.25, "/o", "Club event", 45240000L));
    }

    @Test
    public void roundsCoordinatesAcrossDegreeBoundaryAndUsesSouthernHemisphere() {
        assertEquals(";SOUTH    *010000z9000.00S\\18000.00Eo",
            AprsObjectReport.INSTANCE.encode("SOUTH", -89.999999, 179.999999, "\\o", "", 0L));
    }

    @Test
    public void rejectsOversizedOrNonAprsText() {
        assertFalse(AprsObjectReport.INSTANCE.validName("ABCDEFGHIJ"));
        assertFalse(AprsObjectReport.INSTANCE.validName("CLUB\r"));
        assertFalse(AprsObjectReport.INSTANCE.validComment("café"));
    }
}
