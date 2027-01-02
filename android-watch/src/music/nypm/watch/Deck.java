package music.nypm.watch;

import android.content.*;
import android.graphics.*;
import android.view.*;
import android.widget.*;
import org.json.*;
import java.util.*;

final class Deck {
    private final MainActivity a;
    boolean visible=true;
    private JSONObject remembered;
    private String rememberedSource;
    private JSONArray rememberedLines;
    private String rememberedOrder;
    private boolean rememberedOffline;
    Deck(MainActivity activity){a=activity;}
    void clear(){remembered=null;rememberedLines=null;}

    private class Symbol extends View {
        final int direction;
        final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        Symbol(int direction) {
            super(a);
            this.direction=direction;
            setContentDescription(direction==0?"播放或暂停":direction<0?"上一首":"下一首");
        }
        @Override protected void onDraw(Canvas c){
            c.translate(getWidth()/2f,getHeight()/2f);
            c.scale(a.side/466f,a.side/466f);
            paint.setColor(direction==0?Color.WHITE:a.ink);
            if (direction==0 && a.music!=null && a.music.playing()) {
                c.drawRoundRect(-14,-16,-4,16,3,3,paint);
                c.drawRoundRect(4,-16,14,16,3,3,paint);
            } else {
                if (direction<0) c.scale(-1,1);
                if (direction!=0) {
                    c.drawRoundRect(10,-14,16,14,2,2,paint);
                    c.translate(-5,0);
                    c.scale(.84f,.84f);
                }
                Path path=new Path();
                path.moveTo(-10,-17); path.lineTo(17,0); path.lineTo(-10,17); path.close();
                c.drawPath(path,paint);
            }
        }
    }
    void player(){
        Playback m=a.music;
        if (m==null || m.current()==null) {
            a.page("正在播放");
            a.note(m==null?"正在启动":"队列为空");
            a.button("回到首页",true,a::root);
            return;
        }
        JSONObject track=m.current();
        a.rotaryVolume=true;
        int epoch=a.generation;
        LinearLayout deck=a.box(false);
        deck.setBackground(new android.graphics.drawable.GradientDrawable(
            android.graphics.drawable.GradientDrawable.Orientation.TOP_BOTTOM,
            new int[]{a.soft,a.bg,a.bg}));
        ImageView cover=a.art(track,25);
        cover.setContentDescription("歌曲操作");
        cover.setOnClickListener(v->a.open(()->a.catalog.track(track,m.usingLocal,null)));
        deck.addView(cover,a.p(118),a.p(118));
        TextView title=a.text(Core.title(track),31,a.ink,true);
        a.line(title);
        title.setEllipsize(android.text.TextUtils.TruncateAt.MARQUEE);
        title.setSelected(true);
        deck.addView(title,a.p(346),a.p(46));
        TextView artist=a.text(Core.artists(track),22,a.muted,false);
        a.line(artist);
        deck.addView(artist,a.p(353),a.p(28));
        TextView status=a.text("",19,a.accent,true);
        a.line(status);
        deck.addView(status,a.p(375),a.p(30));
        LinearLayout seek=a.box(true);
        TextView elapsed=a.text("",18,a.muted,false);
        TextView duration=a.text("",18,a.muted,false);
        SeekBar slider=new SeekBar(a);
        slider.setMax(1000);
        slider.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener(){
            public void onStartTrackingTouch(SeekBar b){}
            public void onProgressChanged(SeekBar b,int v,boolean user){
                if (user) elapsed.setText(Dial.clock((int)(v*(long)m.duration()/1000L)));
            }
            public void onStopTrackingTouch(SeekBar b){
                m.seek((int)(b.getProgress()*(long)m.duration()/1000));
            }
        });
        seek.addView(elapsed,a.p(62),a.p(52));
        seek.addView(slider,a.p(210),a.p(52));
        seek.addView(duration,a.p(62),a.p(52));
        deck.addView(seek,a.p(350),a.p(50));
        LinearLayout transport=a.box(true);
        Symbol pause=new Symbol(0);
        for (int dir=-1;dir<=1;dir++) {
            int step=dir;
            Symbol icon=dir==0?pause:new Symbol(dir);
            a.action(icon,dir==0?RoundActivity.BLUE:Color.TRANSPARENT,46,()->{
                if (step==0) m.toggle(); else m.step(step,false);
            });
            transport.addView(icon,a.p(82),a.p(82));
        }
        deck.addView(transport,a.p(284),a.p(86));
        LinearLayout tools=a.box(true);
        tool(tools,"词",()->a.open(this::lyrics));
        tool(tools,"队列",()->a.open(this::queue));
        tool(tools,"更多",()->a.open(this::options));
        deck.addView(tools,a.p(218),a.p(58));
        a.setContentView(deck);
        a.refresh=()->{
            if (track!=m.current()) {a.redraw();return;}
            pause.invalidate();
            status.setText(m.loading?"准备音源…":!m.error.isEmpty()?m.error:
                (m.usingLocal?"本地 · ":"")+m.quality);
        };
        a.refresh.run();
        new Runnable(){
            public void run(){
                if (a.activePage!=epoch) return;
                if (visible && !slider.isPressed()) {
                    int length=m.duration(), pos=m.position();
                    elapsed.setText(Dial.clock(pos));
                    duration.setText(Dial.clock(length));
                    slider.setProgress(length>0?(int)(pos*1000L/length):0);
                }
                Core.main.postDelayed(this,visible?500:2000);
            }
        }.run();
    }
    private void tool(LinearLayout bar,String label,Runnable run){
        TextView text=a.text(label,23,a.accent,true);
        a.action(text,0,18,run);
        bar.addView(text,a.p(70),a.p(58));
    }
    void options(){
        a.page("播放设置");
        Playback m=a.music;
        if (m==null || m.current()==null) return;
        a.button("循环 · "+new String[]{"关闭","列表","单曲"}[m.order.repeat],true,()->{
            m.order.repeat=(m.order.repeat+1)%3;
            Core.prefs.edit().putInt("repeat",m.order.repeat).apply(); a.redraw();
        });
        a.button(m.order.shuffle?"随机 · 开":"随机 · 关",false,()->{
            m.order.shuffle=!m.order.shuffle;
            Core.prefs.edit().putBoolean("shuffle",m.order.shuffle).apply();a.redraw();
        });
        a.button(m.order.reverse?"倒序 · 开":"倒序 · 关",false,()->{
            m.order.reverse=!m.order.reverse;
            Core.prefs.edit().putBoolean("reverse",m.order.reverse).apply();a.redraw();
        });
        a.button("歌曲操作",false,()->a.open(()->a.catalog.track(m.current(),m.usingLocal,null)));
        a.button("输出设备",false,()->a.open(()->a.personal.outputs()));
        a.button("主页面",false,a::root);
    }
    void queue(){ queuePage(a.music==null?0:a.music.order.index/30*30); }
    void queuePage(int offset){
        a.page("播放队列");
        Playback m=a.music;
        if (m==null) return;
        if (m.queue.isEmpty()) a.note("队列为空");
        else a.note("长按移除");
        if (offset>0) a.button("上一页",false,()->a.replace(()->queuePage(offset-30)));
        for (int i=offset;i<Math.min(offset+30,m.queue.size());i++) {
            int position=i;
            JSONObject item=m.queue.get(i);
            LinearLayout row=a.row(Core.title(item),m.order.index==i?"当前曲目":Core.artists(item),item,()->{
                m.select(position); a.onBackPressed();
            });
            row.setOnLongClickListener(v->{m.remove(position);a.redraw();return true;});
        }
        if (m.queue.size()>offset+30) a.button("下一页",false,()->a.replace(()->queuePage(offset+30)));
        a.refresh=a::redraw;
    }

    void lyrics(){
        a.page("歌词");
        Playback m=a.music;
        if (m==null || m.current()==null) return;
        JSONObject item=m.current();
        a.refresh=()->{if (m.current()!=item) a.redraw();};
        boolean offline=m.usingLocal || m.localOnly;
        String order=String.join(",",Core.sources());
        if (item==remembered && order.equals(rememberedOrder) && offline==rememberedOffline) {
            lines(rememberedLines,rememberedSource);return;
        }
        int epoch=a.generation;
        a.async(()->{
            for (String source:Core.sources()) {
                if (a.activePage!=epoch) break;
                JSONArray lines=Downloads.lyrics(item,source);
                if ((lines==null || lines.length()==0) && !offline) {
                    try {lines=Core.get("lyric","id",Catalog.id(item),"source",source).optJSONArray("lines");}
                    catch (Exception ignored) { continue; }
                }
                if (lines!=null && lines.length()>0)
                    return new JSONObject().put("source",source).put("lines",lines);
            }
            return new JSONObject();
        },result->{
            if (!result.has("lines")) {
                a.note("暂无歌词");
                a.button("重试",true,a::redraw);
                return;
            }
            remembered=item;
            rememberedOrder=order;
            rememberedOffline=offline;
            rememberedLines=result.getJSONArray("lines");
            rememberedSource=result.getString("source");
            lines(rememberedLines,rememberedSource);
        });
    }
    private void lines(JSONArray data,String source){
        int epoch=a.generation;
        a.note(source.toUpperCase(Locale.ROOT)+" · 点按定位");
        ArrayList<TextView> views=new ArrayList<>();
        int[] times=new int[data.length()];
        boolean translation=Core.prefs.getBoolean("translation",true);
        boolean romaji=Core.prefs.getBoolean("romaji",false);
        boolean clock=Core.prefs.getBoolean("clock",false);
        for (int i=0;i<data.length();i++){
            JSONObject line=data.optJSONObject(i);
            int time=times[i]=line.optInt("time",-1);
            String label=Core.field(line,"text");
            if (translation && !Core.field(line,"translation").isEmpty()) label+="\n"+line.optString("translation");
            if (romaji && !Core.field(line,"romaji").isEmpty()) label+="\n"+line.optString("romaji");
            if (clock && time>=0) label=Dial.clock(time)+"  "+label;
            TextView v=a.text(label,Core.prefs.getInt("font",29),a.muted,true);
            v.setPadding(a.p(8),a.p(12),a.p(8),a.p(12));
            if (time>=0) v.setOnClickListener(ignored->a.music.seek(time));
            views.add(v);
            a.add(v,RoundActivity.WRAP,8);
        }
        a.column.setPadding(0,a.p(60),0,a.p(210));
        new Runnable(){
            int last=-1;
            public void run(){
                if (epoch!=a.activePage || a.music==null) return;
                if (visible && a.column.getHeight()>0) {
                    int now=a.music.position(),selected=-1;
                    for (int i=0;i<times.length;i++) if (times[i]>=0 && times[i]<=now) selected=i;
                    if (last!=selected) {
                        if (last>=0) views.get(last).setTextColor(a.muted);
                        if (selected>=0) {
                            TextView line=views.get(selected);
                            line.setTextColor(a.accent);
                            a.scroll.smoothScrollTo(0,Math.max(0,line.getTop()+line.getHeight()/2-a.side/2));
                        }
                        last=selected;
                    }
                }
                Core.main.postDelayed(this,visible?300:1600);
            }
        }.run();
    }
}
