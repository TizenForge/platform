// Share one quad between solid boxes and text masks.
Geometry quad;
Shader shapes, letters;
Actor make(Shader &shader, const char *fragment) {
    if (!quad) {
        Property::Map format;
        format.Insert("aPosition", Property::VECTOR2);
        auto buffer = VertexBuffer::New(format);
        float vertices[] = {-.5f, -.5f, .5f, -.5f, -.5f, .5f, .5f, .5f};
        buffer.SetData(vertices, 4);
        quad = Geometry::New();
        quad.AddVertexBuffer(buffer);
        quad.SetType(Geometry::TRIANGLE_STRIP);
    }
    if (!shader)
        shader = Shader::New(R"(
            attribute vec2 aPosition;
            uniform mat4 uMvpMatrix;
            uniform vec3 uSize;
            varying highp vec2 pos;
            void main() {
                pos=aPosition*uSize.xy;
                gl_Position=uMvpMatrix*vec4(pos,0.,1.);
            })",
                             fragment, Shader::Hint::OUTPUT_IS_TRANSPARENT);
    auto a = Actor::New();
    auto renderer = Renderer::New(quad, shader);
    a.AddRenderer(renderer);
    return a;
}
Actor box(int color, int radius = 16) {
    auto a = make(shapes, R"(
            precision highp float;
            uniform vec4 uColor;
            uniform vec3 uSize;
            uniform float radius;
            varying vec2 pos;
            void main(){
                vec2 d=abs(pos)-.5*uSize.xy+radius;
                float alpha=clamp(radius+.5-length(max(d,0.)),0.,1.);
                gl_FragColor=vec4(uColor.rgb,uColor.a*alpha);
            })");
    a.RegisterProperty("radius", float(radius));
    a.SetProperty(Actor::Property::COLOR, rgb(color));
    return a;
}
void mask(Actor a, const std::string &text, int size, bool center) {
    int w = center ? 112 : (size == 28 ? 256 : 640), h = size * 2;
    auto pixels = new unsigned char[w * h * 4]();
    auto surface = cairo_image_surface_create_for_data(pixels, CAIRO_FORMAT_ARGB32, w, h, w * 4);
    auto cr = cairo_create(surface);
    cairo_select_font_face(cr, "SamsungOneUI", CAIRO_FONT_SLANT_NORMAL, CAIRO_FONT_WEIGHT_NORMAL);
    cairo_set_font_size(cr, size);
    cairo_text_extents_t ext;
    cairo_text_extents(cr, text.c_str(), &ext);
    cairo_move_to(cr, center ? (w - ext.x_advance) * .5 : 0, h * .5 + size * .35);
    cairo_show_text(cr, text.c_str());
    cairo_destroy(cr);
    cairo_surface_destroy(surface);
    auto tex = Texture::New(TextureType::TEXTURE_2D, Pixel::RGBA8888, w, h);
    tex.Upload(PixelData::New(pixels, w * h * 4, w, h, Pixel::RGBA8888, PixelData::DELETE_ARRAY));
    auto set = TextureSet::New();
    set.SetTexture(0, tex);
    a.GetRendererAt(0).SetTextures(set);
}
Actor label(std::string text, int size, bool center = false) {
    auto a = make(letters, R"(
            precision highp float;
            varying vec2 pos;
            uniform sampler2D sTexture;
            uniform vec4 uColor;
            uniform vec3 uSize;
            uniform vec3 metrics;
            void main(){
                vec2 p=pos;
                p.x+=metrics.z*uSize.x;
                vec2 uv=p/metrics.xy+vec2(.5-metrics.z,.5);
                if(any(lessThan(uv,vec2(0.)))||any(greaterThan(uv,vec2(1.)))) discard;
                gl_FragColor=vec4(uColor.rgb,uColor.a*texture2D(sTexture,uv).a);
            })");
    a.RegisterProperty("metrics",
                       Vector3(center ? 112 : (size == 28 ? 256 : 640), size * 2, center ? 0.f : .5f));
    mask(a, text, size, center);
    return a;
}
void change(const std::string &text) { mask(last, text, 28, false); }
