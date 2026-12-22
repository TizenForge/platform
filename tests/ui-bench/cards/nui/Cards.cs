using System;
using System.Diagnostics;
using System.IO;
using Tizen.NUI;
using Tizen.NUI.BaseComponents;

class Cards : NUIApplication {
    const string LogFile = "/opt/usr/home/owner/apps_rw/org.example.checks/data/nui.log";
    static Stopwatch clock;
    Window win;
    TextLabel last;
    View[] views = new View[32];
    Animation animation;
    int selected, sequence;

    static void Main(string[] args) {
        clock = Stopwatch.StartNew();
        File.WriteAllText(LogFile, "begin\n");
        try { new Cards().Run(args); }
        catch(Exception ex) { File.AppendAllText(LogFile, ex.ToString()); throw; }
    }

    static Color RGB(int n) => new Color((n>>16)/255f, ((n>>8)&255)/255f, (n&255)/255f, 1);
    T Add<T>(T view, int x, int y, int w, int h) where T : View {
        view.Position2D = new Position2D(x,y);
        view.Size2D = new Size2D(w,h);
        win.Add(view);
        return view;
    }
    TextLabel Label(string text, int size, int x, int y) =>
        Add(new TextLabel { Text=text, PixelSize=size, TextColor=Color.White,
            VerticalAlignment=VerticalAlignment.Center },x,y,1100,size*3/2);
    View Box(int rgb) => Add(new View { BackgroundColor=RGB(rgb),
        CornerRadius=new Vector4(16,16,16,16) },0,0,1,1);

    void Measure(long start) {
        int id = sequence++;
        int card = selected;
        void Report(string stage) {
            double ms = (clock.ElapsedTicks-start)*1000.0/Stopwatch.Frequency;
            File.AppendAllText(LogFile, $"{stage} id={id} card={card} ms={ms:F3}\n");
        }
#if CADENCE
        long previous = 0;
        var samples = new System.Text.StringBuilder();
        void Sample(int i) {
            if (sequence != id+1) return;
            long now = clock.ElapsedTicks;
            if(previous != 0) samples.Append($"interval id={id} ms={(now-previous)*1000.0/Stopwatch.Frequency:F3}\n");
            previous = now;
            if((now-start)*1000.0/Stopwatch.Frequency < 240) win.AddFrameRenderedCallback(Sample,id);
            else File.AppendAllText(LogFile,samples.ToString());
        }
#endif
        win.AddFrameRenderedCallback(i => {
            Report("rendered");
#if CADENCE
            if(id != 0) Sample(i);
#endif
        },id);
        win.AddFramePresentedCallback(i => Report("presented"),id);
    }

    protected override void OnCreate() {
        base.OnCreate();
        win = GetDefaultWindow();
        win.BackgroundColor = RGB(0x101820);
        Label("NUI on the TV",56,96,238);
        last = Label("Last key: ",28,96,356);
        last.TextColor = RGB(0x9aa4b0);
        int[] colors = {0xe04040,0x40a0e0,0x40c080,0xe0a040,0xa060e0,0xe06090,0x50c0c0,0xc0c040};
        for(int i=0;i<8;i++) {
            views[4*i] = Box(0xffffff);
            views[4*i+1] = Box(colors[i]);
            var number = Label((i+1).ToString(),72,0,0);
            number.HorizontalAlignment = HorizontalAlignment.Center;
            views[4*i+2] = number;
            views[4*i+3] = Label($"Card {i+1}",28,0,0);
        }
        Add(new View { BackgroundColor=RGB(0x1c2a38), CornerRadius=new Vector4(10,10,10,10) },100,765,952,72);
        Label("Press down, then OK to type",36,120,778);
        LayoutCards(false);
        win.KeyEvent += (s,e) => {
            long start = clock.ElapsedTicks;
            if(e.Key.State != Key.StateType.Down) return;
            string name = e.Key.KeyPressedName;
            if(name=="Right") selected=Math.Min(7,selected+1);
            else if(name=="Left") selected=Math.Max(0,selected-1);
            else return;
            last.Text="Last key: "+name.ToLowerInvariant();
            LayoutCards(true);
            Measure(start);
        };
        Measure(0);
    }

    void LayoutCards(bool animate) {
        if(animate) {
            animation?.Dispose();
            animation = new Animation(250);
        }
        void Place(View v,int x,int y,int w,int h) {
            var p = new Position(x,y,0);
            var size = new Size(w,h);
            if(!animate) { v.Position=p; v.Size=size; return; }
            animation.AnimateTo(v,"Position",p,new AlphaFunction(AlphaFunction.BuiltinFunctions.EaseOut));
            animation.AnimateTo(v,"Size",size,new AlphaFunction(AlphaFunction.BuiltinFunctions.EaseOut));
        }
        int x=96-400*Math.Max(0,selected-3);
        for(int i=0;i<8;i++) {
            bool active=i==selected;
            int w=active?403:360,h=active?227:203,b=active?4:0;
            Place(views[4*i],x,439,w,h);
            views[4*i].Opacity=active?1:0;
            Place(views[4*i+1],x+b,439+b,w-2*b,h-2*b);
            Place(views[4*i+2],x,439,w,h);
            Place(views[4*i+3],x,451+h,w,42);
            ((TextLabel)views[4*i+3]).TextColor=active?Color.White:RGB(0x9aa4b0);
            x+=w+40;
        }
        animation?.Play();
    }
}
