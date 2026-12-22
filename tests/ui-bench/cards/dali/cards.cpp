#include <dali/public-api/dali-core.h>
#include <dali/public-api/adaptor-framework/application.h>
#include <dali/devel-api/adaptor-framework/window-devel.h>
#include <chrono>
#include <cstdio>
#ifdef TOOLKIT
#include <dali-toolkit/public-api/controls/text-controls/text-label.h>
#include <dali-toolkit/public-api/visuals/color-visual-properties.h>
#include <dali-toolkit/devel-api/visuals/visual-properties-devel.h>
#else
#include <cairo.h>
#endif
using namespace Dali;
using Clock = std::chrono::steady_clock;
struct Host {
    unsigned abi;
    int argc;
    char **argv;
};
struct Cards : ConnectionTracker {
    Clock::time_point start = Clock::now();
    FILE *log = fopen("/opt/usr/home/owner/apps_rw/org.example.checks/data/dali.log", "w");
    Window win;
    int selected = 0, sequence = 0;
    Actor views[32], last;
    void report(const char *stage, int id) {
        double ms = std::chrono::duration<double, std::milli>(Clock::now() - start).count();
        fprintf(log, "%s id=%d card=%d ms=%.3f\n", stage, id, selected, ms);
        fflush(log);
    }
    void rendered(int id) {
        report("rendered", id);
#ifdef CADENCE
        if (id)
            sample(id);
#endif
    }
#ifdef CADENCE
    Clock::time_point previous;
    void sample(int id) {
        previous = Clock::now();
        DevelWindow::AddFrameRenderedCallback(
            win, std::unique_ptr<CallbackBase>(MakeCallback(this, &Cards::gap)), id);
    }
    void gap(int id) {
        if (id != sequence - 1)
            return;
        auto now = Clock::now();
        fprintf(log, "interval id=%d ms=%.3f\n", id,
                std::chrono::duration<double, std::milli>(now - previous).count());
        if (now - start < std::chrono::milliseconds(240))
            sample(id);
        else
            fflush(log);
    }
#endif
    void presented(int id) { report("presented", id); }
    void measure() {
        DevelWindow::AddFrameRenderedCallback(
            win, std::unique_ptr<CallbackBase>(MakeCallback(this, &Cards::rendered)), sequence);
        DevelWindow::AddFramePresentedCallback(
            win, std::unique_ptr<CallbackBase>(MakeCallback(this, &Cards::presented)), sequence++);
    }
    Vector4 rgb(int n) {
        return Vector4((n >> 16) / 255.f, ((n >> 8) & 255) / 255.f, (n & 255) / 255.f, 1.f);
    }
    Actor add(Actor a, int x = 0, int y = 0, int w = 1, int h = 1) {
        a.SetProperty(Actor::Property::PARENT_ORIGIN, ParentOrigin::TOP_LEFT);
        a.SetProperty(Actor::Property::ANCHOR_POINT, AnchorPoint::TOP_LEFT);
        a.SetProperty(Actor::Property::POSITION, Vector3(x, y, 0));
        a.SetProperty(Actor::Property::SIZE, Vector3(w, h, 0));
        win.Add(a);
        return a;
    }
#ifdef TOOLKIT
    Actor box(int color, int radius = 16) {
        auto a = Toolkit::Control::New();
        Property::Map bg;
        bg.Insert(Toolkit::Visual::Property::TYPE, Toolkit::Visual::COLOR);
        bg.Insert(Toolkit::ColorVisual::Property::MIX_COLOR, rgb(color));
        bg.Insert(Toolkit::DevelVisual::Property::CORNER_RADIUS, float(radius));
        a.SetProperty(Toolkit::Control::Property::BACKGROUND, bg);
        return a;
    }
    Actor label(std::string text, int size, bool center = false) {
        using Label = Toolkit::TextLabel;
        auto a = Label::New(text);
        a.SetProperty(Label::Property::PIXEL_SIZE, float(size));
        a.SetProperty(Label::Property::TEXT_COLOR, Color::WHITE);
        a.SetProperty(Label::Property::VERTICAL_ALIGNMENT, "CENTER");
        if (center)
            a.SetProperty(Label::Property::HORIZONTAL_ALIGNMENT, "CENTER");
        return a;
    }
    void change(const std::string &text) { last.SetProperty(Toolkit::TextLabel::Property::TEXT, text); }
#else
#include "core.inc"
#endif
    Animation motion;
    void layout(bool animate) {
        if (animate)
            motion = Animation::New(0.25f);
        auto place = [&](Actor a, int x, int y, int w, int h) {
            Vector3 p(x, y, 0), size(w, h, 0);
            if (animate) {
                motion.AnimateTo(Property(a, Actor::Property::POSITION), p, AlphaFunction::EASE_OUT);
                motion.AnimateTo(Property(a, Actor::Property::SIZE), size, AlphaFunction::EASE_OUT);
            } else {
                a.SetProperty(Actor::Property::POSITION, p);
                a.SetProperty(Actor::Property::SIZE, size);
            }
        };
        int x = 96 - 400 * std::max(0, selected - 3);
        for (int i = 0; i < 8; i++) {
            bool active = i == selected;
            int w = active ? 403 : 360, h = active ? 227 : 203, b = active ? 4 : 0;
            auto v = views + 4 * i;
            place(v[0], x, 439, w, h);
            v[0].SetProperty(Actor::Property::OPACITY, active ? 1.f : 0.f);
            place(v[1], x + b, 439 + b, w - 2 * b, h - 2 * b);
            place(v[2], x, 439, w, h);
            place(v[3], x, 451 + h, w, 42);
            v[3].SetProperty(Actor::Property::COLOR, rgb(active ? 0xffffff : 0x9aa4b0));
            x += w + 40;
        }
        if (animate)
            motion.Play();
    }
    void key(const KeyEvent &e) {
        auto now = Clock::now();
        if (e.GetState() != KeyEvent::DOWN)
            return;
        auto name = e.GetKeyName();
        if (name == "Right")
            selected = std::min(7, selected + 1);
        else if (name == "Left")
            selected = std::max(0, selected - 1);
        else
            return;
        start = now;
        change(name == "Right" ? "Last key: right" : "Last key: left");
        layout(true);
        measure();
    }
    void init(Application &app) {
        win = app.GetWindow();
        win.SetBackgroundColor(rgb(0x101820));
        add(label("DALi on the TV", 56), 96, 238, 1100, 84);
        last = add(label("Last key: ", 28), 96, 356, 1100, 42);
        last.SetProperty(Actor::Property::COLOR, rgb(0x9aa4b0));
        int colors[] = {0xe04040, 0x40a0e0, 0x40c080, 0xe0a040, 0xa060e0, 0xe06090, 0x50c0c0, 0xc0c040};
        for (int i = 0; i < 8; i++) {
            auto n = std::to_string(i + 1);
            views[4 * i] = add(box(0xffffff));
            views[4 * i + 1] = add(box(colors[i]));
            views[4 * i + 2] = add(label(n, 72, true));
            views[4 * i + 3] = add(label("Card " + n, 28));
        }
        add(box(0x1c2a38, 10), 100, 765, 952, 72);
        add(label("Press down, then OK to type", 36), 120, 778, 1100, 54);
        layout(false);
        win.KeyEventSignal().Connect(this, &Cards::key);
        measure();
    }
};
extern "C" int tizenforge_app_main(const Host *host) {
    Cards c;
    c.report("begin", 0);
    int argc = host->argc;
    auto argv = host->argv;
    auto app = Application::New(&argc, &argv);
    app.InitSignal().Connect(&c, &Cards::init);
    app.MainLoop();
    fclose(c.log);
    return 0;
}
