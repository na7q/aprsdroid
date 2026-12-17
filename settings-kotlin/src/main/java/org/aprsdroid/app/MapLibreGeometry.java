package org.aprsdroid.app;

import android.graphics.Bitmap;
import android.graphics.PointF;

import org.maplibre.android.camera.CameraPosition;
import org.maplibre.android.camera.CameraUpdateFactory;
import org.maplibre.android.geometry.LatLng;
import org.maplibre.android.maps.MapLibreMap;
import org.maplibre.android.maps.Style;
import org.maplibre.android.style.sources.GeoJsonSource;

/** Adapts the MapLibre API types compiled with newer Kotlin metadata. */
final class MapLibreGeometry {
    interface ScreenTap {
        boolean select(PointF point);
    }

    interface Snapshot {
        void ready(Bitmap bitmap);
    }

    static void snapshot(MapLibreMap map, Snapshot callback) {
        map.snapshot(callback::ready);
    }

    private MapLibreGeometry() {}

    interface LocationTap {
        boolean select(double latitude, double longitude);
    }

    static void setTapListeners(MapLibreMap map, LocationTap locationTap, ScreenTap shortTap, ScreenTap longTap) {
        map.addOnMapClickListener(point -> locationTap.select(point.getLatitude(), point.getLongitude())
            || shortTap.select(map.getProjection().toScreenLocation(point)));
        map.addOnMapLongClickListener(point -> longTap.select(map.getProjection().toScreenLocation(point)));
    }

    static PointF toScreen(MapLibreMap map, double latitude, double longitude) {
        return map.getProjection().toScreenLocation(new LatLng(latitude, longitude));
    }

    static void move(MapLibreMap map, double latitude, double longitude, Double zoom) {
        LatLng target = new LatLng(latitude, longitude);
        map.moveCamera(zoom == null
            ? CameraUpdateFactory.newLatLng(target)
            : CameraUpdateFactory.newLatLngZoom(target, zoom));
    }

    static void resetNorth(MapLibreMap map) {
        CameraPosition camera = new CameraPosition.Builder(map.getCameraPosition()).bearing(0).build();
        map.animateCamera(CameraUpdateFactory.newCameraPosition(camera));
    }

    static void zoomBy(MapLibreMap map, double delta) {
        map.animateCamera(CameraUpdateFactory.zoomBy(delta));
    }

    static double[] cameraPosition(MapLibreMap map) {
        CameraPosition camera = map.getCameraPosition();
        if (camera.target == null) return null;
        return new double[] {camera.target.getLatitude(), camera.target.getLongitude(), camera.zoom};
    }

    static void addGeoJsonSource(Style style, String sourceId) {
        style.addSource(new GeoJsonSource(sourceId));
    }

    static void setGeoJson(Style style, String sourceId, String data) {
        GeoJsonSource source = style.getSourceAs(sourceId);
        if (source != null) source.setGeoJson(data);
    }
}
