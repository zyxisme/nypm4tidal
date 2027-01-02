package music.nypm.watch;

import android.app.*;
import android.content.*;
import android.content.res.Configuration;
import android.graphics.*;
import android.graphics.drawable.*;
import android.media.AudioManager;
import android.os.*;
import android.text.*;
import android.view.*;
import android.view.inputmethod.*;
import android.widget.*;
import org.json.*;
import java.util.*;
import java.util.concurrent.Callable;

abstract class RoundActivity extends Activity {
    static final int MATCH=-1, WRAP=-2;
    static final int BLUE=0xff335fff;
    int side, bg, tile, ink, muted, accent, soft;
    boolean dark;
    ScrollView scroll;
    LinearLayout column;
    int generation;
    volatile int activePage;
    boolean rotaryVolume;
    Runnable refresh;
    private final Deque<Screen> history=new ArrayDeque<>();
    private Screen screen;
    private float startX,startY;
    private boolean edge;
    private float crown;
    abstract void home();
    abstract void player();
    abstract void downloads();

    static final class Screen {
        final Runnable draw;
        int offset;
        Screen(Runnable draw) { this.draw=draw; }
    }
    @Override public void onCreate(Bundle b) {
        super.onCreate(b);
        Core.init(this);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        getWindow().getDecorView().setSystemUiVisibility(
            View.SYSTEM_UI_FLAG_FULLSCREEN|View.SYSTEM_UI_FLAG_HIDE_NAVIGATION|
            View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY|View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
        android.util.DisplayMetrics m=getResources().getDisplayMetrics();
        side=Math.min(m.widthPixels,m.heightPixels);
        setVolumeControlStream(AudioManager.STREAM_MUSIC);
    }
    int p(float value){ return Dial.px(side,value); }
    void palette(){
        String theme=Core.prefs.getString("theme","深色");
        dark="深色".equals(theme) || ("自动".equals(theme) &&
            (getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK)
                == Configuration.UI_MODE_NIGHT_YES);
        bg=dark?0xff0d1017:0xfffafbff;
        tile=dark?0xff1c2130:0xffeef1f8;
        ink=dark?0xfff6f8ff:0xff111c34;
        muted=dark?0xffa2acc2:0xff53607a;
        accent=dark?0xff91acff:0xff294cd5;
        soft=dark?0xff1f305f:0xffdfe7ff;
    }
    void open(Runnable draw) {
        if (screen!=null) {
            screen.offset=scroll==null?0:scroll.getScrollY();
            history.push(screen);
        }
        screen=new Screen(draw);
        render();
    }
    void root() {
        history.clear();
        screen=new Screen(this::home);
        render();
    }
    void replace(Runnable draw) { screen=new Screen(draw); render(); }
    void redraw() {
        if (screen==null) return;
        screen.offset=scroll==null?0:scroll.getScrollY();
        render();
    }
    void render() {
        generation++;
        activePage=generation;
        rotaryVolume=false;
        crown=0;
        refresh=null;
        column=null;
        scroll=null;
        palette();
        screen.draw.run();
        restoreScroll();
    }
    void restoreScroll(){
        ScrollView current=scroll;
        if (current!=null && screen.offset>0) current.post(() -> {
            if (current==scroll) current.scrollTo(0,screen.offset);
        });
    }
    @Override public void onBackPressed() {
        if (history.isEmpty()) { finish(); return; }
        screen=history.pop();
        render();
    }
    @Override public void onDestroy(){
        activePage=++generation;
        super.onDestroy();
    }
    @Override public boolean dispatchTouchEvent(MotionEvent event){
        switch(event.getActionMasked()){
            case MotionEvent.ACTION_DOWN:
                startX=event.getX(); startY=event.getY(); edge=startX<p(68);
                break;
            case MotionEvent.ACTION_UP:
                if (edge && event.getX()-startX>p(105) && Math.abs(startY-event.getY())<p(70)) {
                    event.setAction(MotionEvent.ACTION_CANCEL);
                    super.dispatchTouchEvent(event);
                    onBackPressed();
                    return true;
                }
                break;
        }
        return super.dispatchTouchEvent(event);
    }
    @Override public boolean dispatchGenericMotionEvent(MotionEvent e) {
        if (e.getActionMasked()==MotionEvent.ACTION_SCROLL) {
            float amount=e.getAxisValue(MotionEvent.AXIS_SCROLL);
            if (amount==0) amount=e.getAxisValue(MotionEvent.AXIS_VSCROLL);
            if (amount!=0 && rotate(amount)) return true;
        }
        return super.dispatchGenericMotionEvent(e);
    }
    @Override public boolean dispatchKeyEvent(KeyEvent e){
        int key=e.getKeyCode();
        if (!(getCurrentFocus() instanceof EditText) &&
            (key==KeyEvent.KEYCODE_DPAD_DOWN || key==KeyEvent.KEYCODE_DPAD_UP)) {
            if (e.getAction()==KeyEvent.ACTION_DOWN) rotate(key==KeyEvent.KEYCODE_DPAD_UP?1:-1);
            return true;
        }
        return super.dispatchKeyEvent(e);
    }
    boolean rotate(float amount) {
        if (rotaryVolume) {
            crown+=amount;
            if (Math.abs(crown)>=0.5f) {
                getSystemService(AudioManager.class).adjustStreamVolume(AudioManager.STREAM_MUSIC,
                    crown>0?AudioManager.ADJUST_RAISE:AudioManager.ADJUST_LOWER,AudioManager.FLAG_SHOW_UI);
                crown=0;
            }
        } else if (scroll!=null) {
            scroll.smoothScrollBy(0,Dial.scroll(side,amount));
        } else return false;
        return true;
    }
    GradientDrawable shape(int color,int radius){
        GradientDrawable rect=new GradientDrawable();
        rect.setCornerRadius(p(radius)); rect.setColor(color);
        return rect;
    }
    void action(View v,int color,int radius,Runnable run) {
        if (run==null) { v.setBackground(shape(color,radius)); return; }
        v.setBackground(new RippleDrawable(android.content.res.ColorStateList.valueOf(0x446b98ff),
            shape(color,radius),shape(Color.WHITE,radius)));
        v.setOnClickListener(ignore -> run.run());
    }
    LinearLayout box(boolean horizontal) {
        LinearLayout b=new LinearLayout(this);
        b.setOrientation(horizontal?LinearLayout.HORIZONTAL:LinearLayout.VERTICAL);
        b.setGravity(Gravity.CENTER);
        return b;
    }
    TextView text(String s,int size,int color,boolean bold) {
        TextView t=new TextView(this);
        t.setText(s);
        t.setIncludeFontPadding(false);
        t.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX,p(size));
        t.setTextColor(color);
        t.setGravity(Gravity.CENTER);
        t.setTypeface(Typeface.create("sans-serif",bold?Typeface.BOLD:Typeface.NORMAL));
        return t;
    }
    void line(TextView t){
        t.setSingleLine(true);
        t.setEllipsize(TextUtils.TruncateAt.END);
    }
    ImageView art(JSONObject item,int radius) {
        ImageView image=new ImageView(this);
        image.setScaleType(ImageView.ScaleType.CENTER_CROP);
        image.setBackground(shape(tile,radius));
        image.setClipToOutline(true);
        image.setImageResource(R.drawable.icon);
        if (item!=null) Core.image(image,item);
        return image;
    }
    void add(View v,int height,int gap) {
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(MATCH,height<0?WRAP:p(height));
        lp.topMargin=p(gap);
        column.addView(v,lp);
    }
    void page(String title) {
        scroll=new ScrollView(this);
        scroll.setVerticalScrollBarEnabled(false);
        scroll.setBackgroundColor(bg);
        scroll.setClipToPadding(false);
        scroll.setPadding(p(62),0,p(62),0);
        column=box(false);
        column.setGravity(Gravity.CENTER_HORIZONTAL);
        column.setPadding(0,p(45),0,p(144));
        scroll.addView(column,MATCH,WRAP);
        if (title!=null) {
            TextView top=text(title,35,ink,true);
            top.setMaxLines(2);
            top.setEllipsize(TextUtils.TruncateAt.END);
            top.setPadding(p(27),0,p(27),0);
            top.setMinHeight(p(60));
            top.setOnClickListener(v -> onBackPressed());
            add(top,WRAP,0);
        }
        setContentView(scroll);
        scroll.setFocusableInTouchMode(true);
        scroll.requestFocus();
    }
    void note(String label) {
        TextView t=text(label,23,muted,false);
        t.setPadding(p(10),p(9),p(10),p(9));
        add(t,WRAP,10);
    }
    TextView button(String name,boolean primary,Runnable run) {
        TextView b=text(name,26,primary?Color.WHITE:ink,true);
        b.setMaxLines(2);
        b.setEllipsize(TextUtils.TruncateAt.END);
        b.setPadding(p(10),0,p(10),0);
        action(b,primary?BLUE:tile,27,run);
        add(b,74,10);
        return b;
    }
    LinearLayout row(String name,String subtitle,JSONObject item,Runnable run) {
        LinearLayout b=box(true);
        b.setPadding(p(13),0,p(13),0);
        if (item!=null) b.addView(art(item,16),p(60),p(60));
        LinearLayout labels=box(false);
        labels.setPadding(p(11),0,p(6),0);
        TextView label=text(name,26,ink,true);
        line(label);
        label.setGravity(Gravity.START|Gravity.CENTER_VERTICAL);
        labels.addView(label,MATCH,WRAP);
        if (subtitle!=null && !subtitle.isEmpty()) {
            TextView secondary=text(subtitle,20,muted,false);
            line(secondary);
            secondary.setGravity(Gravity.START|Gravity.CENTER_VERTICAL);
            labels.addView(secondary,MATCH,WRAP);
        }
        b.addView(labels,new LinearLayout.LayoutParams(0,WRAP,1));
        if (item==null) b.addView(text("›",33,accent,true),p(32),MATCH);
        action(b,tile,25,run);
        add(b,item==null?76:86,10);
        return b;
    }
    EditText input(String hint,Runnable submit) {
        EditText e=new EditText(this);
        e.setHint(hint);
        e.setHintTextColor(muted); e.setTextColor(ink);
        e.setSingleLine(true);
        e.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX,p(26));
        e.setBackground(shape(tile,24));
        e.setPadding(p(24),0,p(24),0);
        e.setImeOptions(EditorInfo.IME_ACTION_DONE);
        e.setOnEditorActionListener((v,key,event)->{ if (key==EditorInfo.IME_ACTION_DONE) { submit.run(); return true; } return false; });
        add(e,76,10);
        return e;
    }
    void toast(String s){ Toast.makeText(this,s,Toast.LENGTH_SHORT).show(); }
    interface Result { void show(JSONObject obj) throws Exception; }
    void fetch(String route,Result result,String... args) {
        async(() -> Core.get(route,args),result);
    }
    void async(Callable<JSONObject> request,Result result) {
        int epoch=generation;
        TextView loading=text("加载中…",24,muted,false);
        add(loading,70,10);
        Core.workers.execute(() -> {
            try {
                JSONObject data=request.call();
                Core.main.post(() -> {
                    if (epoch!=generation) return;
                    column.removeView(loading);
                    int children=column.getChildCount();
                    try {
                        result.show(data);
                        if (epoch==generation && children==column.getChildCount()) note("暂无内容");
                        restoreScroll();
                    } catch (Exception ignored) { if (epoch==generation) note("资料暂不可用"); }
                });
            } catch (Exception ex) {
                Core.main.post(() -> {
                    if (epoch!=generation) return;
                    int status=ex instanceof Core.Failure?((Core.Failure)ex).status:0;
                    loading.setText(status==401 || status==403 ? "需要授权" : "暂不可用");
                    button("重试",false,()->{ if (epoch==generation) redraw(); });
                });
            }
        });
    }
    void confirm(String label,Runnable run) {
        open(() -> {
            page("请确认");
            note(label);
            button("取消",false,this::onBackPressed);
            button("确认",true,() -> { onBackPressed(); run.run(); });
        });
    }
}
