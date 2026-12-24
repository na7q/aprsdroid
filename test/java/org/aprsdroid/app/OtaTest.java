package org.aprsdroid.app;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class OtaTest {
    private static final long NOW = 1_800_000_000_000L;
    private final OtaProtocol protocol = OtaProtocol.INSTANCE;
    private final OtaLogbook logbook = OtaLogbook.INSTANCE;

    @Test public void commands() {
        assertEquals("HOST", protocol.commandOf("qrv on the hill"));
        assertEquals("CQ", protocol.commandOf("CQ!"));
        assertEquals("QSL", protocol.commandOf("@K1ABC QSL tnx"));
        assertEquals("CHASE", protocol.commandOf("@K1ABC hello"));
        assertTrue(protocol.isRfOnly("HOST"));
        assertFalse(protocol.isRfOnly("CHASE"));
        assertFalse(protocol.isValidText("bad|text"));
        assertEquals("K1ABC-7", protocol.qslTarget("QSL k1abc-7 73").getFirst());
    }

    @Test public void cqPage() {
        OtaProtocol.Page<OtaProtocol.Op> page = protocol.parseCq("CQ! 1/2 5 OK1ABC-7 JO70fc 12 K1XY _ _", NOW);
        assertEquals(2, page.getPages());
        assertEquals("OK1ABC-7", page.getItems().get(0).getStation());
        assertEquals(Long.valueOf(NOW + 12 * 60_000L), page.getItems().get(0).getExpiresAt());
        assertEquals("", page.getItems().get(1).getGrid());
        assertNull(page.getItems().get(1).getExpiresAt());
        assertNull(protocol.parseCq("hello", NOW));
    }

    @Test public void hostingAndChasing() {
        OtaProtocol.Session session = new OtaProtocol.Session();
        session.follow("Send a position report within 5 min to go on the air", NOW, "N7AA-9");
        assertEquals("HOST", session.getAwaitingBeacon());
        session.follow("N7AA-9 is on the air!", NOW, "N7AA-9");
        assertTrue(session.getHosting());
        session.follow("DE K1ABC-7 CN87 hi", NOW, "N7AA-9");
        assertEquals("K1ABC-7", session.getChasers().get(0));
        session.follow("Now chasing W7XYZ.", NOW, "N7AA-9");
        assertEquals("W7XYZ", session.getChasing());
        session.follow("DE W7XYZ QSL 73", NOW, "N7AA-9");
        assertEquals("", session.getChasing());
        assertTrue(session.hasWorked("W7XYZ-5", NOW));
        session.expire(NOW + 61 * 60_000L);
        assertFalse(session.getHosting());
    }

    @Test public void botRefusals() {
        assertEquals("K1ABC", protocol.refusedQsl("No chase from K1ABC to confirm"));
        assertEquals("K1ABC-7", protocol.refusedQsl("Your QSL for k1abc-7 must be sent via RF."));
        assertNull(protocol.refusedQsl("73"));
        OtaProtocol.Session session = new OtaProtocol.Session();
        session.follow("Send a position report within 5 mins to chase W7XYZ", NOW, "N7AA");
        assertEquals("CHASE", session.getAwaitingBeacon());
        session.follow("No position report from your client. See aprsota.org/beacon", NOW, "N7AA");
        assertEquals("", session.getAwaitingBeacon());
    }

    @Test public void rateLimit() {
        OtaProtocol.RateLimiter limiter = new OtaProtocol.RateLimiter();
        limiter.note("CQ", NOW);
        assertEquals(180_000L, limiter.waitFor("CQ", NOW));
        assertEquals(0L, limiter.waitFor("CQ", NOW + 180_000L));
        assertEquals(0L, limiter.waitFor("DONE", NOW));
    }

    @Test public void gridAndAdif() {
        assertEquals("CN87uo", protocol.gridOf(47.6062, -122.3321));
        OtaLogbook.Qso qso = new OtaLogbook.Qso(1, false, "K1ABC-7", "CN87", "", "tnx", 0L);
        String record = logbook.record(qso, "N7AA-9", "2m");
        assertTrue(record.startsWith("<CALL:5>K1ABC <QSO_DATE:8>19700101 <TIME_ON:6>000000 <BAND:2>2m "));
        assertTrue(record.contains("<SIG_INFO:7>K1ABC-7 "));
        assertTrue(record.endsWith("<EOR>"));
        assertTrue(logbook.eqslFile("me", "p w", record).contains("<EQSL_PSWD:3>p w "));
    }

    @Test public void templates() {
        OtaTemplates t = OtaTemplates.INSTANCE;
        String saved = t.add(t.add("", " 599 from EM63 "), "73");
        assertEquals("599 from EM63\n73", saved);
        assertEquals("73\n599 from EM63", t.add(saved, "599 from EM63"));
        assertEquals(saved, t.add(saved, "  "));
        assertEquals("73", t.remove(saved, "599 from EM63"));
        assertTrue(t.list("").isEmpty());
    }

    @Test public void serviceReplies() {
        assertEquals(OtaLogbook.Outcome.SENT, logbook.parseQrz("RESULT=OK&LOGID=1&COUNT=1").getOutcome());
        assertEquals(OtaLogbook.Outcome.DUPLICATE,
            logbook.parseQrz("RESULT=FAIL&REASON=Unable+to+add+QSO+to+database:+duplicate").getOutcome());
        assertEquals(OtaLogbook.Outcome.FATAL, logbook.parseQrz("RESULT=AUTH").getOutcome());
        assertEquals(OtaLogbook.Outcome.SENT,
            logbook.parseEqsl("<HTML>Result: 1 out of 1 records added<BR></HTML>").getOutcome());
        assertEquals(OtaLogbook.Outcome.DUPLICATE, logbook.parseEqsl(
            "Warning: Y=2024 Bad record: Duplicate<BR>Result: 0 out of 1 records added").getOutcome());
        assertEquals(OtaLogbook.Outcome.FATAL,
            logbook.parseEqsl("Error: No match on eQSL_User/eQSL_Pswd").getOutcome());
    }
}
