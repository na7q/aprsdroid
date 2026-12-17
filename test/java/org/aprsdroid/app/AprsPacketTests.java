package org.aprsdroid.app;

import org.junit.Test;

import static org.junit.Assert.*;

public class AprsPacketTests {
	@Test
	public void testBasic() {
		assertEquals(18403, AprsPacket.passcode("AB1CD"));
	}

	@Test
	public void readsEncodedAltitudeWithoutInventingMissingAltitude() {
		assertNull(AprsPacket.encodedAltitudeFeet("!4903.50N/07201.75W>123/045"));
		assertEquals(Integer.valueOf(122), AprsPacket.encodedAltitudeFeet("!/!!!!!!!!>;H3"));
		assertEquals(Integer.valueOf(1240), AprsPacket.encodedAltitudeFeet(
			"`abcdefgh`" + AprsPacket.altitude(1240.0)));
	}
}
