package music.nypm.watch;

import android.content.*;
import android.os.*;
import android.view.*;
import android.widget.*;
import org.json.*;
import java.util.*;

public final class MainActivity extends RoundActivity {
    Playback music;
    final Catalog catalog=new Catalog(this);
    final Personal personal=new Personal(this);
    final Deck deck=new Deck(this);
    boolean bound;

    private final ServiceConnection connection=new ServiceConnection(){
        public void onServiceConnected(ComponentName n,IBinder binder){
            music=((Playback.Local)binder).service();
            redraw();
        }
        public void onServiceDisconnected(ComponentName n){ music=null; }
    };
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        Core.listener=() -> { if (refresh!=null) refresh.run(); };
        bound=bindService(new Intent(this,Playback.class),connection,BIND_AUTO_CREATE);
        root();
        handle(getIntent());
    }
    @Override public void onNewIntent(Intent intent) { super.onNewIntent(intent); handle(intent); }
    void handle(Intent intent) {
        if ("播放".equals(intent.getAction())) open(this::player);
        else if ("下载".equals(intent.getAction())) open(this::downloads);
    }
    @Override public void onDestroy(){
        Core.listener=null;
        if (bound) unbindService(connection);
        deck.clear();
        super.onDestroy();
    }
    @Override public void onStop(){
        super.onStop();
        deck.visible=false;
    }
    @Override public void onStart(){
        super.onStart();
        deck.visible=true;
    }
    @Override void home() {
        page(null);
        column.setPadding(0,p(27),0,p(128));
        column.addView(art(null,32),p(58),p(58));
        add(text("nypm4tidal",34,ink,true),45,4);
        if (music!=null && music.current()!=null) {
            JSONObject item=music.current();
            row(Core.title(item),music.playing()?"正在播放":"继续播放",item,() -> open(this::player));
            refresh=() -> { if (music==null || item!=music.current()) redraw(); };
        }
        LinearLayout pair=box(true);
        quick(pair,"每日推荐",true,()->open(()->catalog.mix(true)));
        pair.addView(new View(this),p(10),1);
        quick(pair,"私人 FM",false,()->open(()->catalog.mix(false)));
        add(pair,74,12);
        row("搜索","歌曲、专辑、艺人",null,()->open(catalog::search));
        row("发现","新专辑、分类、Mix",null,()->open(catalog::explore));
        row("音乐库","我的收藏与歌单",null,()->open(catalog::library));
        row("已下载","离线播放",null,()->open(this::downloads));
        row("账号","登录与播放授权",null,()->open(personal::account));
        row("设置","音质、歌词与外观",null,()->open(personal::settings));
        fetch("page",obj -> catalog.modules(obj,false),"name","pages/home");
    }
    private void quick(LinearLayout parent,String title,boolean primary,Runnable run) {
        TextView item=text(title,25,primary?0xffffffff:accent,true);
        action(item,primary?BLUE:soft,26,run);
        parent.addView(item,new LinearLayout.LayoutParams(0,MATCH,1));
    }
    void play(List<JSONObject> items,int index,boolean offline) {
        if (music==null) { toast("播放器正在启动"); return; }
        music.start(items,index,offline);
        open(this::player);
    }
    @Override void player() { deck.player(); }
    @Override void downloads() { personal.downloads(); }
}
