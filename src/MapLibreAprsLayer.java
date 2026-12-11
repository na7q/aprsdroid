package org.aprsdroid.app;

import android.graphics.Bitmap;
import androidx.annotation.Keep;
import org.maplibre.android.style.layers.CustomLayer;

@Keep
final class MapLibreAprsLayer {
    static {
        System.loadLibrary("aprsdroid_maplibre");
    }

    private long handle = create();

    CustomLayer styleLayer(float density) {
        return new CustomLayer("aprs-symbols", createHost(handle, density));
    }

    void setStations(double[] coordinates, Bitmap[] bitmaps) {
        update(handle, coordinates, bitmaps);
    }

    void close() {
        if (handle == 0) return;
        release(handle);
        handle = 0;
    }

    private native long create();
    private native long createHost(long handle, float density);
    private native void update(long handle, double[] coordinates, Bitmap[] bitmaps);
    private native void release(long handle);
}
