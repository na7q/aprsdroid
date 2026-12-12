// CustomLayerHost ABI from MapLibre Native android-v11.8.8 (BSD-2-Clause).
#include <android/bitmap.h>
#include <GLES3/gl3.h>
#include <jni.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <memory>
#include <mutex>
#include <optional>
#include <unordered_map>
#include <vector>

namespace mbgl::style {
struct CustomLayerRenderParameters {
    double width, height, latitude, longitude, zoom, bearing, pitch, fieldOfView;
    std::array<double, 16> projectionMatrix;
};

class CustomLayerHost {
public:
    virtual ~CustomLayerHost() = default;
    virtual void initialize() = 0;
    virtual void render(const CustomLayerRenderParameters&) = 0;
    virtual void contextLost() = 0;
    virtual void deinitialize() = 0;
};
}

namespace {
constexpr double pi = 3.14159265358979323846;

struct Sprite {
    int width, height;
    std::vector<uint8_t> rgba;
};
struct Station {
    double x, y;
    std::shared_ptr<Sprite> sprite;
};
struct Data {
    std::mutex mutex;
    std::vector<Station> stations;
};
using Handle = std::shared_ptr<Data>;

GLuint compile(GLenum type, const char* source) {
    const auto shader = glCreateShader(type);
    glShaderSource(shader, 1, &source, nullptr);
    glCompileShader(shader);
    GLint compiled = GL_FALSE;
    glGetShaderiv(shader, GL_COMPILE_STATUS, &compiled);
    if (!compiled) {
        glDeleteShader(shader);
        return 0;
    }
    return shader;
}

// The custom layer shares MapLibre's graphics context. Restore the state that
// the overlay changes so raster and trail draws can keep their cached bindings.
struct ScopedOverlayState {
    GLint program, arrayBuffer, vertexArray, textureUnit, texture, unpackAlignment;
    GLint srcRgb, dstRgb, srcAlpha, dstAlpha, equationRgb, equationAlpha;
    const GLboolean depth = glIsEnabled(GL_DEPTH_TEST);
    const GLboolean stencil = glIsEnabled(GL_STENCIL_TEST);
    const GLboolean cull = glIsEnabled(GL_CULL_FACE);
    const GLboolean scissor = glIsEnabled(GL_SCISSOR_TEST);
    const GLboolean blend = glIsEnabled(GL_BLEND);

    ScopedOverlayState() {
        glGetIntegerv(GL_CURRENT_PROGRAM, &program);
        glGetIntegerv(GL_ARRAY_BUFFER_BINDING, &arrayBuffer);
        glGetIntegerv(GL_VERTEX_ARRAY_BINDING, &vertexArray);
        glGetIntegerv(GL_ACTIVE_TEXTURE, &textureUnit);
        glActiveTexture(GL_TEXTURE0);
        glGetIntegerv(GL_TEXTURE_BINDING_2D, &texture);
        glGetIntegerv(GL_UNPACK_ALIGNMENT, &unpackAlignment);
        glGetIntegerv(GL_BLEND_SRC_RGB, &srcRgb);
        glGetIntegerv(GL_BLEND_DST_RGB, &dstRgb);
        glGetIntegerv(GL_BLEND_SRC_ALPHA, &srcAlpha);
        glGetIntegerv(GL_BLEND_DST_ALPHA, &dstAlpha);
        glGetIntegerv(GL_BLEND_EQUATION_RGB, &equationRgb);
        glGetIntegerv(GL_BLEND_EQUATION_ALPHA, &equationAlpha);
    }

    ~ScopedOverlayState() {
        glBindTexture(GL_TEXTURE_2D, texture);
        glActiveTexture(textureUnit);
        glPixelStorei(GL_UNPACK_ALIGNMENT, unpackAlignment);
        glBlendEquationSeparate(equationRgb, equationAlpha);
        glBlendFuncSeparate(srcRgb, dstRgb, srcAlpha, dstAlpha);
        restore(GL_BLEND, blend);
        restore(GL_SCISSOR_TEST, scissor);
        restore(GL_CULL_FACE, cull);
        restore(GL_STENCIL_TEST, stencil);
        restore(GL_DEPTH_TEST, depth);
        glBindVertexArray(vertexArray);
        glBindBuffer(GL_ARRAY_BUFFER, arrayBuffer);
        glUseProgram(program);
    }

    static void restore(GLenum capability, GLboolean enabled) {
        if (enabled) glEnable(capability);
        else glDisable(capability);
    }
};

class Overlay final : public mbgl::style::CustomLayerHost {
public:
    explicit Overlay(Handle data) : data(std::move(data)) {}

    void initialize() override {
        constexpr auto vertex = R"(
            attribute vec2 corner;
            uniform vec4 bounds;
            varying vec2 uv;
            void main() {
                uv = corner;
                gl_Position = vec4(mix(bounds.xy, bounds.zw, uv), 0.0, 1.0);
            })";
        constexpr auto fragment = R"(
            precision mediump float;
            uniform sampler2D sprite;
            uniform float bottom;
            varying vec2 uv;
            void main() {
                if (uv.y > bottom) discard;
                gl_FragColor = texture2D(sprite, uv);
            })";
        const auto vs = compile(GL_VERTEX_SHADER, vertex);
        const auto fs = compile(GL_FRAGMENT_SHADER, fragment);
        if (vs && fs) {
            program = glCreateProgram();
            glAttachShader(program, vs);
            glAttachShader(program, fs);
            glBindAttribLocation(program, 0, "corner");
            glLinkProgram(program);
            GLint linked = GL_FALSE;
            glGetProgramiv(program, GL_LINK_STATUS, &linked);
            if (linked) {
                bounds = glGetUniformLocation(program, "bounds");
                bottom = glGetUniformLocation(program, "bottom");
                constexpr GLfloat corners[] = {0, 0, 1, 0, 0, 1, 1, 1};
                const ScopedOverlayState saved;
                glGenVertexArrays(1, &vertexArray);
                glBindVertexArray(vertexArray);
                glGenBuffers(1, &vertexBuffer);
                glBindBuffer(GL_ARRAY_BUFFER, vertexBuffer);
                glBufferData(GL_ARRAY_BUFFER, sizeof(corners), corners, GL_STATIC_DRAW);
                glEnableVertexAttribArray(0);
                glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, nullptr);
            } else {
                glDeleteProgram(program);
                program = 0;
            }
        }
        glDeleteShader(vs);
        glDeleteShader(fs);
    }

    void render(const mbgl::style::CustomLayerRenderParameters& frame) override {
        if (!program || frame.width <= 0 || frame.height <= 0) return;
        std::vector<Station> stations;
        {
            const std::lock_guard lock(data->mutex);
            stations = data->stations;
        }
        std::optional<ScopedOverlayState> saved;
        const double world = 512 * std::exp2(frame.zoom);
        const double center = (frame.longitude + 180) / 360;
        const auto& m = frame.projectionMatrix;
        for (const auto& station : stations) {
            const double x = (station.x + std::round(center - station.x)) * world;
            const double y = station.y * world;
            const double w = m[3] * x + m[7] * y + m[15];
            if (w <= 0) continue;
            const double screenX = (m[0] * x + m[4] * y + m[12]) / w;
            const double screenY = (m[1] * x + m[5] * y + m[13]) / w;
            const auto& sprite = *station.sprite;
            const double dx = sprite.width / (frame.width * density);
            const double dy = sprite.height / (frame.height * density);
            if (std::abs(screenX) > 1 + dx || std::abs(screenY) > 1 + dy) continue;
            if (!saved) {
                saved.emplace();
                glUseProgram(program);
                glBindVertexArray(vertexArray);
                glDisable(GL_DEPTH_TEST);
                glDisable(GL_STENCIL_TEST);
                glDisable(GL_CULL_FACE);
                glDisable(GL_SCISSOR_TEST);
                glEnable(GL_BLEND);
                glBlendEquation(GL_FUNC_ADD);
                glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
                glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
            }
            auto [it, inserted] = textures.try_emplace(station.sprite, 0);
            if (inserted) {
                glGenTextures(1, &it->second);
                glBindTexture(GL_TEXTURE_2D, it->second);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
                glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, sprite.width, sprite.height,
                             0, GL_RGBA, GL_UNSIGNED_BYTE, sprite.rgba.data());
            } else {
                glBindTexture(GL_TEXTURE_2D, it->second);
            }
            glUniform4f(bounds, screenX - dx, screenY + dy, screenX + dx, screenY - dy);
            glUniform1f(bottom, frame.zoom >= 8 ? 1.f : .5f + 12.f * density / sprite.height);
            glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        }
        saved.reset();
        for (auto it = textures.begin(); it != textures.end();) {
            if (it->first.use_count() == 1) {
                glDeleteTextures(1, &it->second);
                it = textures.erase(it);
            } else {
                ++it;
            }
        }
    }

    void contextLost() override {
        textures.clear();
        program = vertexBuffer = vertexArray = 0;
    }

    void deinitialize() override {
        for (const auto& entry : textures) glDeleteTextures(1, &entry.second);
        glDeleteVertexArrays(1, &vertexArray);
        glDeleteBuffers(1, &vertexBuffer);
        glDeleteProgram(program);
        contextLost();
    }

    float density = 1;

private:
    Handle data;
    GLuint program = 0, vertexBuffer = 0, vertexArray = 0;
    GLint bounds = -1, bottom = -1;
    std::unordered_map<std::shared_ptr<Sprite>, GLuint> textures;
};
}

extern "C" JNIEXPORT jlong JNICALL
Java_org_aprsdroid_app_MapLibreAprsLayer_create(JNIEnv*, jobject) {
    return reinterpret_cast<jlong>(new Handle(std::make_shared<Data>()));
}

extern "C" JNIEXPORT jlong JNICALL
Java_org_aprsdroid_app_MapLibreAprsLayer_createHost(JNIEnv*, jobject, jlong handle, jfloat density) {
    auto overlay = new Overlay(*reinterpret_cast<Handle*>(handle));
    overlay->density = density;
    return reinterpret_cast<jlong>(overlay);
}

extern "C" JNIEXPORT void JNICALL
Java_org_aprsdroid_app_MapLibreAprsLayer_update(JNIEnv* env, jobject, jlong handle,
                                               jdoubleArray locations, jobjectArray bitmaps) {
    const int count = env->GetArrayLength(bitmaps);
    std::vector<double> coordinates(count * 2);
    env->GetDoubleArrayRegion(locations, 0, count * 2, coordinates.data());
    std::vector<Station> stations;
    stations.reserve(count);
    for (int i = 0; i < count; ++i) {
        auto bitmap = env->GetObjectArrayElement(bitmaps, i);
        AndroidBitmapInfo info{};
        void* pixels = nullptr;
        if (AndroidBitmap_getInfo(env, bitmap, &info) == ANDROID_BITMAP_RESULT_SUCCESS &&
            info.format == ANDROID_BITMAP_FORMAT_RGBA_8888 &&
            AndroidBitmap_lockPixels(env, bitmap, &pixels) == ANDROID_BITMAP_RESULT_SUCCESS) {
            auto sprite = std::make_shared<Sprite>();
            sprite->width = info.width;
            sprite->height = info.height;
            const auto* start = static_cast<const uint8_t*>(pixels);
            for (uint32_t row = 0; row < info.height; ++row) {
                const auto* line = start + row * info.stride;
                sprite->rgba.insert(sprite->rgba.end(), line, line + info.width * 4);
            }
            AndroidBitmap_unlockPixels(env, bitmap);
            const double lat = std::clamp(coordinates[2 * i], -85.051129, 85.051129) * pi / 180;
            stations.push_back({(coordinates[2 * i + 1] + 180) / 360,
                                (1 - std::asinh(std::tan(lat)) / pi) / 2, std::move(sprite)});
        }
        env->DeleteLocalRef(bitmap);
    }
    auto& data = **reinterpret_cast<Handle*>(handle);
    const std::lock_guard lock(data.mutex);
    data.stations.swap(stations);
}

extern "C" JNIEXPORT void JNICALL
Java_org_aprsdroid_app_MapLibreAprsLayer_release(JNIEnv*, jobject, jlong handle) {
    delete reinterpret_cast<Handle*>(handle);
}
