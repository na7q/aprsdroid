package org.aprsdroid.app;

import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.util.Log;
import org.mapsforge.v3.android.maps.DebugSettings;
import org.mapsforge.v3.android.maps.mapgenerator.JobParameters;
import org.mapsforge.v3.android.maps.mapgenerator.MapGeneratorJob;
import org.mapsforge.v3.android.maps.mapgenerator.databaserenderer.DatabaseRenderer;
import org.mapsforge.v3.android.maps.mapgenerator.JobTheme;
import org.mapsforge.v3.core.Tile;
import org.mapsforge.v3.map.reader.MapDatabase;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.Closeable;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.SocketException;
import java.nio.charset.StandardCharsets;
import java.util.Locale;
import java.util.UUID;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Exposes user-selected offline raster tiles to MapLibre, on loopback only. */
final class OfflineRasterTiles implements Closeable {
    private final ServerSocket listener;
    private final Source source;
    private final String token = UUID.randomUUID().toString();
    private final Pattern route = Pattern.compile("GET /" + token + "/([0-9]{1,2})/([0-9]{1,10})/([0-9]{1,10}) HTTP/1\\.[01]");

    static OfflineRasterTiles open(String path) throws IOException {
        File file = new File(path);
        if (!file.isFile() || !file.canRead()) throw new IOException("Map file is unreadable");
        String name = file.getName().toLowerCase(Locale.ROOT);
        Source source;
        if (name.endsWith(".map")) source = new MapsforgeSource(file);
        else if (name.endsWith(".mbtiles")) source = new MbtilesSource(file);
        else throw new IOException("Unsupported offline map format");
        try {
            return new OfflineRasterTiles(source);
        } catch (IOException | RuntimeException failure) {
            source.close();
            throw failure;
        }
    }

    private OfflineRasterTiles(Source source) throws IOException {
        this.source = source;
        listener = new ServerSocket(0, 32, InetAddress.getByName("127.0.0.1"));
        Thread worker = new Thread(this::serve, "APRS offline map tiles");
        worker.setDaemon(true);
        worker.start();
    }

    String url() {
        return "http://127.0.0.1:" + listener.getLocalPort() + "/" + token + "/{z}/{x}/{y}";
    }

    int maxZoom() {
        return source.maxZoom();
    }

    private void serve() {
        try {
            while (!listener.isClosed()) {
                try (Socket client = listener.accept()) {
                    client.setSoTimeout(2000);
                    respond(client);
                } catch (SocketException failure) {
                    if (!listener.isClosed()) Log.w("OfflineRasterTiles", "Local tile socket failed", failure);
                } catch (IOException | RuntimeException failure) {
                    Log.w("OfflineRasterTiles", "Local tile request failed", failure);
                }
            }
        } finally {
            source.close();
        }
    }

    private void respond(Socket client) throws IOException {
        InputStream input = new BufferedInputStream(client.getInputStream());
        String request = readLine(input);
        Matcher match = route.matcher(request);
        int headerBytes = 0;
        String header;
        do {
            header = readLine(input);
            headerBytes += header.length() + 2;
            if (headerBytes > 8192) return;
        } while (!header.isEmpty());
        byte[] data = null;
        if (match.matches()) {
            int z = Integer.parseInt(match.group(1));
            long x = Long.parseLong(match.group(2));
            long y = Long.parseLong(match.group(3));
            if (z <= source.maxZoom() && x < (1L << z) && y < (1L << z))
                data = source.tile(z, x, y);
        }
        OutputStream output = client.getOutputStream();
        if (data == null || data.length < 3) {
            output.write("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".getBytes(StandardCharsets.US_ASCII));
            return;
        }
        String mime = data[0] == (byte) 0xff && data[1] == (byte) 0xd8 ? "image/jpeg" : "image/png";
        String response = "HTTP/1.1 200 OK\r\nContent-Type: " + mime + "\r\nContent-Length: "
                + data.length + "\r\nConnection: close\r\n\r\n";
        output.write(response.getBytes(StandardCharsets.US_ASCII));
        output.write(data);
    }

    private static String readLine(InputStream input) throws IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        for (int c; (c = input.read()) != -1 && c != '\n'; ) {
            if (bytes.size() >= 2048) throw new IOException("Overlong tile request");
            if (c != '\r') bytes.write(c);
        }
        return new String(bytes.toByteArray(), StandardCharsets.US_ASCII);
    }

    @Override
    public void close() throws IOException {
        listener.close();
    }

    private interface Source {
        byte[] tile(int zoom, long x, long y);
        int maxZoom();
        void close();
    }

    private static final class MbtilesSource implements Source {
        private final SQLiteDatabase database;
        private final int storedMaxZoom;
        private final boolean xyz;

        MbtilesSource(File file) throws IOException {
            database = SQLiteDatabase.openDatabase(file.getPath(), null, SQLiteDatabase.OPEN_READONLY);
            try {
                String format = metadata("format");
                if (format != null && !format.equalsIgnoreCase("png") && !format.equalsIgnoreCase("jpg")
                        && !format.equalsIgnoreCase("jpeg")) throw new IOException("MBTiles must contain PNG or JPG tiles");
                xyz = "xyz".equalsIgnoreCase(metadata("scheme"));
                try (Cursor rows = database.rawQuery("SELECT max(zoom_level) FROM tiles", null)) {
                    if (!rows.moveToFirst() || rows.isNull(0)) throw new IOException("MBTiles contains no tiles");
                    storedMaxZoom = Math.max(0, Math.min(30, rows.getInt(0)));
                }
            } catch (IOException | RuntimeException failure) {
                database.close();
                throw failure;
            }
        }

        private String metadata(String name) {
            try (Cursor rows = database.rawQuery("SELECT value FROM metadata WHERE name = ?", new String[]{name})) {
                return rows.moveToFirst() ? rows.getString(0) : null;
            }
        }

        public byte[] tile(int zoom, long x, long y) {
            if (zoom <= storedMaxZoom) return readTile(zoom, x, y);

            // Serve real child tiles so MapLibre does not have to stretch a parent texture.
            int shift = zoom - storedMaxZoom;
            long scale = 1L << shift;
            byte[] data = readTile(storedMaxZoom, x >> shift, y >> shift);
            if (data == null) return null;
            Bitmap parent = BitmapFactory.decodeByteArray(data, 0, data.length);
            if (parent == null) return null;
            Bitmap child = null;
            try {
                int width = parent.getWidth();
                int height = parent.getHeight();
                long childX = x & (scale - 1);
                long childY = y & (scale - 1);
                int left = (int) (childX * width / scale);
                int top = (int) (childY * height / scale);
                int right = Math.max(left + 1, (int) ((childX + 1) * width / scale));
                int bottom = Math.max(top + 1, (int) ((childY + 1) * height / scale));
                child = Bitmap.createBitmap(Tile.TILE_SIZE, Tile.TILE_SIZE, Bitmap.Config.ARGB_8888);
                new Canvas(child).drawBitmap(parent, new Rect(left, top, right, bottom),
                        new Rect(0, 0, child.getWidth(), child.getHeight()), new Paint(Paint.FILTER_BITMAP_FLAG));
                ByteArrayOutputStream png = new ByteArrayOutputStream();
                return child.compress(Bitmap.CompressFormat.PNG, 100, png) ? png.toByteArray() : null;
            } finally {
                if (child != null) child.recycle();
                parent.recycle();
            }
        }

        private byte[] readTile(int zoom, long x, long y) {
            long row = xyz ? y : (1L << zoom) - 1 - y;
            try (Cursor rows = database.rawQuery(
                    "SELECT tile_data FROM tiles WHERE zoom_level = ? AND tile_column = ? AND tile_row = ?",
                    new String[]{Integer.toString(zoom), Long.toString(x), Long.toString(row)})) {
                if (!rows.moveToFirst()) return null;
                byte[] data = rows.getBlob(0);
                return data != null && data.length >= 8 &&
                        ((data[0] == (byte) 0x89 && data[1] == 'P' && data[2] == 'N' && data[3] == 'G')
                        || (data[0] == (byte) 0xff && data[1] == (byte) 0xd8)) ? data : null;
            }
        }

        public int maxZoom() { return Math.max(storedMaxZoom, 23); }
        public void close() { database.close(); }
    }

    private enum BundledTheme implements JobTheme {
        OSMARENDER;

        public String getRelativePathPrefix() {
            return "/org/mapsforge/android/maps/rendertheme/osmarender/";
        }

        public InputStream getRenderThemeAsStream() {
            // The V3 theme is packaged with the app, not with Android's Thread class.
            return OfflineRasterTiles.class.getResourceAsStream(getRelativePathPrefix() + "osmarender.xml");
        }
    }

    private static final class MapsforgeSource implements Source {
        private final File file;
        private final MapDatabase database = new MapDatabase();
        private final DatabaseRenderer renderer = new DatabaseRenderer();
        private final JobParameters parameters = new JobParameters(BundledTheme.OSMARENDER, 1f);
        private final DebugSettings debug = new DebugSettings(false, false, false);
        private final Bitmap bitmap;
        private final ByteArrayOutputStream png = new ByteArrayOutputStream();

        MapsforgeSource(File file) throws IOException {
            this.file = file;
            org.mapsforge.v3.map.reader.header.FileOpenResult result = database.openFile(file);
            if (!result.isSuccess()) {
                database.closeFile();
                throw new IOException(result.getErrorMessage());
            }
            renderer.setMapDatabase(database);
            bitmap = Bitmap.createBitmap(Tile.TILE_SIZE, Tile.TILE_SIZE, Bitmap.Config.ARGB_8888);
        }

        public byte[] tile(int zoom, long x, long y) {
            bitmap.eraseColor(0);
            MapGeneratorJob job = new MapGeneratorJob(new Tile(x, y, (byte) zoom), file, parameters, debug);
            if (!renderer.executeJob(job, bitmap)) return null;
            png.reset();
            return bitmap.compress(Bitmap.CompressFormat.PNG, 100, png) ? png.toByteArray() : null;
        }

        public int maxZoom() { return renderer.getZoomLevelMax(); }
        public void close() {
            renderer.cleanup();
            database.closeFile();
            bitmap.recycle();
        }
    }
}
