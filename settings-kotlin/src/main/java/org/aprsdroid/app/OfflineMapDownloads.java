package org.aprsdroid.app;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.PointF;
import android.graphics.RectF;
import android.util.Log;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Deque;
import java.util.HashSet;
import java.util.List;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.UUID;
import java.util.Set;

import okhttp3.Dispatcher;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.Response;
import okhttp3.ResponseBody;
import org.maplibre.android.camera.CameraUpdateFactory;
import org.maplibre.android.geometry.LatLng;
import org.maplibre.android.geometry.LatLngBounds;
import org.maplibre.android.maps.MapLibreMap;
import org.maplibre.android.module.http.HttpRequestUtil;
import org.maplibre.android.offline.OfflineManager;
import org.maplibre.android.offline.OfflineRegion;
import org.maplibre.android.offline.OfflineRegionError;
import org.maplibre.android.offline.OfflineRegionStatus;
import org.maplibre.android.offline.OfflineTilePyramidRegionDefinition;

/** Uses the MapLibre offline APIs without exposing their Kotlin metadata to the legacy compiler. */
final class OfflineMapDownloads {
    static final String STYLE_URL = "https://tiles.openfreemap.org/styles/liberty";
    static final int MAX_TILE_ZOOM = 14;
    static final long MAX_TILES = 3000;
    private static final long MAX_BYTES = 49_000_000;
    private static final int MAX_SECTIONS = 256;
    private static final double MERCATOR_LIMIT = 85.05112878;
    private static final String HOST = "tiles.openfreemap.org";
    static final OfflineMapDownloads INSTANCE = new OfflineMapDownloads();

    interface Listener {
        void changed(boolean complete, String error);
    }

    interface ListCallback {
        void listed(List<SavedArea> areas);
        void failed(String error);
    }

    interface StatusCallback {
        void loaded(boolean complete, long bytes);
        void failed(String error);
    }

    interface ErrorCallback {
        void failed(String error);
    }

    static final class Area {
        private final LatLngBounds bounds;
        final double latitude;
        final double longitude;

        private Area(LatLngBounds bounds) {
            this.bounds = bounds;
            LatLng center = bounds.getCenter();
            latitude = center.getLatitude();
            longitude = center.getLongitude();
        }
    }

    private static final String GROUP_PREFIX = "APRSdroid offline area v1";

    private static String[] groupMetadata(String metadata) {
        String[] fields = metadata.split("\n", 4);
        return fields.length == 4 && GROUP_PREFIX.equals(fields[0]) ? fields : null;
    }

    static final class SavedArea {
        private final List<OfflineRegion> regions = new ArrayList<>();
        private final SharedPreferences names;
        private final String groupId;
        private final int expectedSections;
        final String name;

        private SavedArea(SharedPreferences names, String metadata, String[] group) {
            this.names = names;
            groupId = group == null ? null : group[1];
            expectedSections = group == null ? 1 : Integer.parseInt(group[2]);
            name = groupId == null ? metadata : names.getString(groupId, group[3]);
        }

        void status(StatusCallback callback) {
            readStatus(0, regions.size() == expectedSections, 0, callback);
        }

        private void readStatus(int index, boolean complete, long bytes, StatusCallback callback) {
            if (index == regions.size()) {
                callback.loaded(complete, bytes);
                return;
            }
            regions.get(index).getStatus(new OfflineRegion.OfflineRegionStatusCallback() {
                @Override public void onStatus(OfflineRegionStatus status) {
                    if (status == null) callback.failed("No offline region status");
                    else readStatus(index + 1, complete && isComplete(status),
                        bytes + status.getCompletedResourceSize(), callback);
                }
                @Override public void onError(String error) { callback.failed(error); }
            });
        }

        void show(MapLibreMap map) {
            LatLngBounds combined = null;
            for (OfflineRegion region : regions) {
                LatLngBounds bounds = region.getDefinition().getBounds();
                if (bounds == null) continue;
                combined = combined == null ? bounds : LatLngBounds.from(
                    Math.max(combined.latitudeNorth, bounds.latitudeNorth),
                    Math.max(combined.longitudeEast, bounds.longitudeEast),
                    Math.min(combined.latitudeSouth, bounds.latitudeSouth),
                    Math.min(combined.longitudeWest, bounds.longitudeWest));
            }
            if (combined != null) {
                OfflineRegion first = regions.get(0);
                map.moveCamera(CameraUpdateFactory.newLatLngBounds(combined,
                    first.getDefinition().getMinZoom(), first.getDefinition().getMaxZoom(), 0));
            }
        }

        void rename(String name, ErrorCallback callback) {
            if (groupId != null) {
                names.edit().putString(groupId, name).apply();
                return;
            }
            regions.get(0).updateMetadata(name.getBytes(StandardCharsets.UTF_8),
                new OfflineRegion.OfflineRegionUpdateMetadataCallback() {
                    @Override public void onUpdate(byte[] metadata) {}
                    @Override public void onError(String error) { callback.failed(error); }
                });
        }

        void delete(ErrorCallback callback) { deleteRegion(0, callback); }

        private void deleteRegion(int index, ErrorCallback callback) {
            if (index == regions.size()) {
                if (groupId != null) names.edit().remove(groupId).apply();
                return;
            }
            regions.get(index).delete(new OfflineRegion.OfflineRegionDeleteCallback() {
                @Override public void onDelete() { deleteRegion(index + 1, callback); }
                @Override public void onError(String error) { callback.failed(error); }
            });
        }
    }

    private static final class Budget {
        private long remaining = MAX_BYTES;
        private final Set<String> requestedTiles = new HashSet<>();
        private boolean exhausted;

        synchronized void requestTile(String path) throws IOException {
            if (requestedTiles.contains(path)) return;
            if (requestedTiles.size() >= MAX_TILES) {
                exhausted = true;
                throw new IOException("Offline map tile limit reached");
            }
            requestedTiles.add(path);
        }

        synchronized void consume(int bytes) throws IOException {
            remaining -= bytes;
            if (remaining < 0) {
                exhausted = true;
                throw new IOException("Offline map download size limit reached");
            }
        }
        synchronized boolean isExhausted() { return exhausted; }
    }

    private final Deque<Area> pendingSections = new ArrayDeque<>();
    private String batchId;
    private String batchMetadata;
    private long totalWeight;
    private long finishedWeight;
    private long currentWeight;
    private long finishedTiles;
    private long finishedBytes;
    private int sectionCount;
    private Context batchContext;
    private int batchMinZoom;
    private int batchMaxZoom;
    private float batchDensity;

    private volatile Budget budget;
    private OfflineRegion active;
    private OfflineRegionStatus progress;
    private boolean busy;
    private boolean retrying;
    private boolean cancelRequested;
    private Listener listener;

    private OfflineMapDownloads() {
        Dispatcher regularDispatcher = new Dispatcher();
        regularDispatcher.setMaxRequestsPerHost(20);
        OkHttpClient regular = new OkHttpClient.Builder().dispatcher(regularDispatcher).build();

        Dispatcher providerDispatcher = new Dispatcher();
        providerDispatcher.setMaxRequestsPerHost(4);
        OkHttpClient provider = regular.newBuilder().dispatcher(providerDispatcher)
            .addInterceptor(chain -> {
                Request request = chain.request();
                Budget download = budget;
                String path = request.url().encodedPath();
                if (download != null && (path.startsWith("/planet/") || path.startsWith("/natural_earth/"))) {
                    download.requestTile(path);
                }
                Response response = chain.proceed(request.newBuilder()
                    .header("User-Agent", "APRSdroid-MapLibre/1 (+https://github.com/na7q/aprsdroid)")
                    .build());
                ResponseBody body = response.body();
                if (download == null || body == null) return response;

                try (ResponseBody ignored = body) {
                    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                    byte[] buffer = new byte[8192];
                    InputStream input = body.byteStream();
                    for (int count; (count = input.read(buffer)) != -1; ) {
                        download.consume(count);
                        bytes.write(buffer, 0, count);
                    }
                    return response.newBuilder()
                        .body(ResponseBody.create(body.contentType(), bytes.toByteArray())).build();
                }
            }).build();
        HttpRequestUtil.setOkHttpClient(request -> {
            String host = request.url().host();
            if ("tile.openstreetmap.org".equals(host)) {
                request = request.newBuilder()
                    .header("User-Agent", "APRSdroid-MapLibre/1 (+https://github.com/na7q/aprsdroid)")
                    .build();
            }
            return (HOST.equals(host) ? provider : regular).newCall(request);
        });
    }

    void setListener(Listener listener) { this.listener = listener; }
    boolean isBusy() { return busy; }
    boolean isRetrying() { return retrying; }
    long completedResources() { return progress.getCompletedResourceCount(); }
    long requiredResources() {
        return progress != null && progress.isRequiredResourceCountPrecise()
            ? progress.getRequiredResourceCount() : 0;
    }
    boolean hasProgress() { return progress != null; }
    long completedTiles() { return finishedTiles + (progress == null ? 0 : progress.getCompletedTileCount()); }
    long completedBytes() { return finishedBytes + (progress == null ? 0 : progress.getCompletedResourceSize()); }

    static Area screenArea(MapLibreMap map, RectF rect) {
        PointF[] corners = { new PointF(rect.left, rect.top), new PointF(rect.right, rect.top),
            new PointF(rect.right, rect.bottom), new PointF(rect.left, rect.bottom) };
        double north = -MERCATOR_LIMIT;
        double south = MERCATOR_LIMIT;
        double west = Double.POSITIVE_INFINITY;
        double east = Double.NEGATIVE_INFINITY;
        for (PointF corner : corners) {
            LatLng point = map.getProjection().fromScreenLocation(corner);
            north = Math.max(north, Math.min(point.getLatitude(), MERCATOR_LIMIT));
            south = Math.min(south, Math.max(point.getLatitude(), -MERCATOR_LIMIT));
            west = Math.min(west, point.getLongitude());
            east = Math.max(east, point.getLongitude());
        }
        // Normalize a viewport centered on a wrapped copy of the world.
        double offset = Math.floor(((east + west) / 2 + 180) / 360) * 360;
        west -= offset;
        east -= offset;
        if (!(north > south && east > west && west >= -180 && east <= 180 && east - west <= 180)) return null;
        return new Area(LatLngBounds.from(north, east, south, west));
    }

    static List<Area> sections(Area area, int minZoom, int maxZoom) {
        List<Area> sections = new ArrayList<>();
        Deque<Area> remaining = new ArrayDeque<>();
        remaining.push(area);
        while (!remaining.isEmpty()) {
            Area part = remaining.pop();
            if (tileCount(part, minZoom, maxZoom) <= MAX_TILES) {
                sections.add(part);
                continue;
            }
            if (sections.size() + remaining.size() + 2 > MAX_SECTIONS) return Collections.emptyList();
            LatLngBounds bounds = part.bounds;
            double north = bounds.latitudeNorth, south = bounds.latitudeSouth;
            double west = bounds.longitudeWest, east = bounds.longitudeEast;
            double yNorth = mercatorY(north), ySouth = mercatorY(south);
            if ((east - west) / 360 >= ySouth - yNorth) {
                double middle = (west + east) / 2;
                remaining.push(new Area(LatLngBounds.from(north, east, south, middle)));
                remaining.push(new Area(LatLngBounds.from(north, middle, south, west)));
            } else {
                double middle = Math.toDegrees(Math.atan(Math.sinh(Math.PI * (1 - yNorth - ySouth))));
                remaining.push(new Area(LatLngBounds.from(middle, east, south, west)));
                remaining.push(new Area(LatLngBounds.from(north, east, middle, west)));
            }
        }
        return sections;
    }

    static long tileCount(Area area, int minZoom, int maxZoom) {
        maxZoom = Math.min(maxZoom, MAX_TILE_ZOOM);
        long count = 0;
        for (int zoom = minZoom; zoom <= maxZoom; zoom++) count += tilesAtZoom(area.bounds, zoom);
        // Liberty adds 256px terrain tiles through zoom 6, one level above its vector zoom.
        for (int zoom = minZoom; zoom <= Math.min(6, maxZoom + 1); zoom++) count += tilesAtZoom(area.bounds, zoom);
        return count;
    }

    private static long tilesAtZoom(LatLngBounds bounds, int zoom) {
        int side = 1 << zoom;
        long west = tileIndex((bounds.longitudeWest + 180) / 360, side);
        long east = tileIndex((bounds.longitudeEast + 180) / 360, side);
        long north = tileIndex(mercatorY(bounds.latitudeNorth), side);
        long south = tileIndex(mercatorY(bounds.latitudeSouth), side);
        return (east - west + 1) * (south - north + 1);
    }

    private static long tileIndex(double normalized, int side) {
        return Math.max(0, Math.min(side - 1, (long) Math.floor(normalized * side)));
    }

    private static double mercatorY(double latitude) {
        return (1 - Math.log(Math.tan(Math.PI / 4 + Math.toRadians(latitude) / 2)) / Math.PI) / 2;
    }

    private static OfflineManager manager(Context context) {
        return OfflineManager.getInstance(context.getApplicationContext());
    }

    void list(Context context, ListCallback callback) {
        manager(context).listOfflineRegions(new OfflineManager.ListOfflineRegionsCallback() {
            @Override public void onList(OfflineRegion[] regions) {
                List<SavedArea> saved = new ArrayList<>();
                Map<String, SavedArea> groups = new LinkedHashMap<>();
                SharedPreferences names = context.getSharedPreferences("offline_area_names", Context.MODE_PRIVATE);
                if (regions != null) for (OfflineRegion region : regions) {
                    if (!STYLE_URL.equals(region.getDefinition().getStyleURL())
                            || (active != null && region.getId() == active.getId())) continue;
                    String metadata = new String(region.getMetadata(), StandardCharsets.UTF_8);
                    String[] group = groupMetadata(metadata);
                    if (group != null && group[1].equals(batchId)) continue;
                    SavedArea area = group == null ? null : groups.get(group[1]);
                    if (area == null) {
                        area = new SavedArea(names, metadata, group);
                        saved.add(area);
                        if (group != null) groups.put(group[1], area);
                    }
                    area.regions.add(region);
                }
                callback.listed(saved);
            }

            @Override public void onError(String error) { callback.failed(error); }
        });
    }

    int sectionCount() { return sectionCount; }
    int currentSection() { return sectionCount - pendingSections.size(); }

    int areaPercent() {
        long required = requiredResources();
        double fraction = required == 0 ? 0 : Math.min(1, (double) completedResources() / required);
        return totalWeight == 0 ? 0 : Math.min(99, (int) (100 * (finishedWeight + currentWeight * fraction) / totalWeight));
    }

    void startSections(Context context, List<Area> sections, int minZoom, int maxZoom, float density, String name) {
        if (busy || sections.isEmpty()) return;
        batchContext = context.getApplicationContext();
        batchMinZoom = minZoom;
        batchMaxZoom = maxZoom;
        batchDensity = density;
        sectionCount = sections.size();
        batchId = sectionCount > 1 ? UUID.randomUUID().toString() : null;
        batchMetadata = batchId == null ? name : GROUP_PREFIX + "\n" + batchId + "\n" + sectionCount + "\n" + name;
        totalWeight = 0;
        for (Area section : sections) totalWeight += Math.max(1, tileCount(section, minZoom, maxZoom));
        finishedWeight = 0;
        finishedTiles = 0;
        finishedBytes = 0;
        pendingSections.addAll(sections);
        startNextSection();
    }

    private void startNextSection() {
        Area section = pendingSections.removeFirst();
        currentWeight = Math.max(1, tileCount(section, batchMinZoom, batchMaxZoom));
        start(batchContext, section, batchMinZoom, batchMaxZoom, batchDensity, batchMetadata);
    }

    private void start(Context context, Area area, int minZoom, int maxZoom, float density, String name) {
        if (busy) return;
        busy = true;
        cancelRequested = false;
        retrying = false;
        progress = null;
        budget = new Budget();
        OfflineTilePyramidRegionDefinition definition =
            new OfflineTilePyramidRegionDefinition(STYLE_URL, area.bounds, minZoom, maxZoom, density);
        manager(context).createOfflineRegion(definition, name.getBytes(StandardCharsets.UTF_8),
            new OfflineManager.CreateOfflineRegionCallback() {
                @Override public void onCreate(OfflineRegion region) {
                    active = region;
                    if (cancelRequested) {
                        finish(false, null);
                        return;
                    }
                    region.setObserver(new OfflineRegion.OfflineRegionObserver() {
                        @Override public void onStatusChanged(OfflineRegionStatus status) {
                            if (active != region) return;
                            if (progress == null ? status.getCompletedResourceCount() > 0
                                    : status.getCompletedResourceCount() > progress.getCompletedResourceCount()) {
                                retrying = false;
                            }
                            progress = status;
                            if (status.getCompletedTileCount() > MAX_TILES
                                    || status.getCompletedResourceSize() >= MAX_BYTES) {
                                finish(false, "Offline map area exceeds the download limit");
                            } else if (isComplete(status)) {
                                finish(true, null);
                            } else {
                                notifyListener(false, null);
                            }
                        }

                        @Override public void onError(OfflineRegionError error) {
                            if (active != region) return;
                            Budget currentBudget = budget;
                            if (currentBudget != null && currentBudget.isExhausted()) {
                                finish(false, "Offline map area exceeds the download limit");
                            } else if (OfflineRegionError.REASON_CONNECTION.equals(error.getReason())
                                    || OfflineRegionError.REASON_SERVER.equals(error.getReason())) {
                                // MapLibre retries transient failures while the region stays active.
                                retrying = true;
                                notifyListener(false, null);
                            } else {
                                finish(false, error.getMessage());
                            }
                        }

                        @Override public void mapboxTileCountLimitExceeded(long limit) {
                            if (active == region) finish(false, "Offline tile limit reached");
                        }
                    });
                    region.setDownloadState(OfflineRegion.STATE_ACTIVE);
                    notifyListener(false, null);
                }

                @Override public void onError(String error) { finish(false, error); }
            });
        notifyListener(false, null);
    }

    void cancel() {
        if (!busy) return;
        cancelRequested = true;
        if (active != null) finish(false, null);
    }

    private static boolean isComplete(OfflineRegionStatus status) {
        return status.isRequiredResourceCountPrecise() && status.isComplete();
    }

    private void finish(boolean complete, String error) {
        OfflineRegion region = active;
        active = null;
        if (region != null) {
            region.setObserver(null);
            region.setDownloadState(OfflineRegion.STATE_INACTIVE);
        }
        budget = null;
        if (region != null && !complete) {
            region.delete(new OfflineRegion.OfflineRegionDeleteCallback() {
                @Override public void onDelete() { done(false, error); }
                @Override public void onError(String deleteError) {
                    Log.w("OfflineMaps", deleteError);
                    done(false, error == null ? deleteError : error);
                }
            });
        } else {
            done(complete, error);
        }
    }

    private void done(boolean complete, String error) {
        busy = false;
        retrying = false;
        if (complete && progress != null) {
            finishedWeight += currentWeight;
            finishedTiles += progress.getCompletedTileCount();
            finishedBytes += progress.getCompletedResourceSize();
        }
        progress = null;
        if (error != null) Log.w("OfflineMaps", "Download failed: " + error);
        if (complete && !pendingSections.isEmpty()) {
            startNextSection();
            return;
        }
        pendingSections.clear();
        sectionCount = 0;
        batchContext = null;
        batchId = null;
        batchMetadata = null;
        notifyListener(complete, error);
    }

    private void notifyListener(boolean complete, String error) {
        if (listener != null) listener.changed(complete, error);
    }
}
