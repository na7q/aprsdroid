package org.aprsdroid.app;

import org.junit.Test;

import java.nio.charset.StandardCharsets;
import java.util.List;

import static org.junit.Assert.*;

public class MessagePacketPartsTest {
    @Test
    public void leavesOneFullPacketUnnumbered() {
        String text = String.join("", java.util.Collections.nCopies(67, "x"));
        assertEquals(java.util.Collections.singletonList(text), MessagePacketParts.split(text, 67));
    }

    @Test
    public void prefersWordBoundaries() {
        String first = String.join("", java.util.Collections.nCopies(10, "hello "));
        assertEquals(java.util.Arrays.asList("1/2 " + first, "2/2 everyone"),
                MessagePacketParts.split(first + "everyone", 67));
    }

    @Test
    public void budgetsForTwoDigitNumberingAndMultibyteText() {
        String text = String.join("", java.util.Collections.nCopies(150, "🙂"));
        List<String> parts = MessagePacketParts.split(text, 67);
        assertTrue(parts.size() >= 10);
        StringBuilder joined = new StringBuilder();
        for (int index = 0; index < parts.size(); index++) {
            String part = parts.get(index);
            String prefix = (index + 1) + "/" + parts.size() + " ";
            assertTrue(part.startsWith(prefix));
            assertTrue(part.getBytes(StandardCharsets.UTF_8).length <= 67);
            joined.append(part.substring(prefix.length()));
        }
        assertEquals(text, joined.toString());
    }
}
