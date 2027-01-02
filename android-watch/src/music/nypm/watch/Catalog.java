package music.nypm.watch;

import android.view.*;
import android.widget.*;
import org.json.*;
import java.util.*;

final class Catalog {
    private final MainActivity a;
    Catalog(MainActivity activity){a=activity;}
    static final String[] kinds={"track","album","artist","playlist","video"};
    static final String[] labels={"歌曲","专辑","艺人","歌单","MV"};
    static String id(JSONObject item){return Core.field(item,"id");}

    void search(){
        a.page("搜索");
        EditText[] box=new EditText[1];
        box[0]=a.input("输入关键词",()->results(box[0],"track","歌曲"));
        for (int i=0;i<kinds.length;i++) {
            int k=i;
            a.button("搜索"+labels[i],i==0,()->results(box[0],kinds[k],labels[k]));
        }
    }
    private void results(EditText input,String type,String label){
        String term=input.getText().toString().trim();
        if (term.isEmpty()) {a.toast("先输入关键词");return;}
        list(label,"search","",null,"keywords",term,"kind",type);
    }
    void explore(){
        a.page("发现");
        a.button("最新专辑",true,()->a.open(()->{
            a.page("最新专辑");
            a.fetch("page",obj->modules(obj,true),"name","pages/home");
        }));
        a.button("排行榜",false,()->category("热门音乐","pages/explore_top_music"));
        a.button("我的 Mix",false,()->a.open(()->{
            a.page("我的 Mix");
            a.fetch("mixes",obj->items(obj.getJSONArray("items"),"mix",null));
        }));
        a.fetch("explore/links",obj->{
            JSONArray groups=obj.getJSONArray("items");
            for (int i=0;i<groups.length();i++){
                JSONObject group=groups.getJSONObject(i);
                a.note(Core.title(group));
                items(group.getJSONArray("links"),"link",null);
            }
        });
    }
    void category(String name,String path) {
        a.open(()->{
            a.page(name);
            a.fetch("page",data->modules(data,false),"name",path);
        });
    }
    void modules(JSONObject data,boolean albumsOnly) throws Exception {
        JSONArray modules=data.getJSONArray("modules");
        for (int i=0;i<modules.length();i++){
            JSONObject module=modules.getJSONObject(i);
            if (albumsOnly && !module.optString("kind").startsWith("ALBUM_LIST")) continue;
            String name=Core.title(module);
            String dataPath=Core.field(module,"dataPath"), more=Core.field(module,"morePath");
            JSONArray rows=module.optJSONArray("items");
            if (rows==null || rows.length()==0) continue;
            if (albumsOnly) {
                items(rows,"",null);
                if (!dataPath.isEmpty() && module.optInt("total")>rows.length())
                    next(name,"page/data","",null,rows.length(),"path",dataPath);
                return;
            }
            a.row(name,"浏览全部",rows.getJSONObject(0).optJSONObject("album"),()->a.open(()->{
                a.page(name);
                items(rows,"",null);
                if (!dataPath.isEmpty() && module.optInt("total")>rows.length())
                    next(name,"page/data","",null,rows.length(),"path",dataPath);
                else if (!more.isEmpty()) a.button("更多",false,()->category(name,more));
            }));
        }
    }
    void mix(boolean daily){
        a.page(daily?"每日推荐":"私人 FM");
        a.async(()->{
            JSONArray array=Core.get("mixes").getJSONArray("items");
            ArrayList<JSONObject> mixes=new ArrayList<>();
            for (int i=0;i<array.length();i++) {
                JSONObject mix=array.getJSONObject(i);
                boolean match="My Daily Discovery".equalsIgnoreCase(Core.title(mix));
                if (daily==match || (!daily && array.length()==1)) mixes.add(mix);
            }
            if (!daily) Collections.shuffle(mixes);
            JSONArray songs=new JSONArray();
            for (JSONObject mix:mixes) {
                JSONArray entries;
                try {
                    entries=Core.get("mix/items","id",id(mix),"limit",daily?"100":"50").getJSONArray("items");
                } catch(Exception e){ if (daily) throw e; else continue; }
                int start=daily || entries.length()==0?0:new Random().nextInt(entries.length());
                for (int n=0;n<entries.length() && (daily || n<12);n++) {
                    JSONObject track=entries.getJSONObject((start+n)%entries.length()).optJSONObject("track");
                    if (track!=null) songs.put(track);
                }
                if (daily || songs.length()>=24) break;
            }
            return new JSONObject().put("items",songs);
        },obj->{
            JSONArray songs=obj.getJSONArray("items");
            if (songs.length()==0) a.note("当前账号暂无可用 Mix");
            else items(songs,"track",null);
            if (!daily) a.button("换一批",false,a::redraw);
        });
    }
    void library(){
        a.page("音乐库");
        a.button("我的歌单",true,()->list("我的歌单","user/playlists","playlist",null));
        a.button("创建歌单",false,()->create(null));
        for (int i=0;i<kinds.length;i++){
            int k=i;
            a.button("收藏的"+labels[i],false,()->list(labels[k],"liked","",null,"kind",kinds[k]));
        }
    }
    void list(String title,String route,String type,String playlist,String... pairs) {
        a.open(()->paged(title,route,type,playlist,0,pairs));
    }
    private void next(String title,String route,String type,String playlist,int offset,String... pairs){
        a.button("下一页",false,()->a.open(()->paged(title,route,type,playlist,offset,pairs)));
    }
    private void paged(String title,String route,String type,String playlist,int offset,String... pairs){
        a.page(title);
        ArrayList<String> args=new ArrayList<>(Arrays.asList(pairs));
        Collections.addAll(args,"limit","40","offset",String.valueOf(offset));
        a.fetch(route,obj->{
            JSONArray rows=obj.getJSONArray("items");
            items(rows,type,playlist);
            int count=Math.max(rows.length(),obj.optInt("loadedItems"));
            if (count>0 && offset+count<obj.optInt("total")) next(title,route,type,playlist,offset+count,pairs);
        },args.toArray(new String[0]));
    }
    void items(JSONArray rows,String type,String playlist){
        ArrayList<JSONObject> tracks=new ArrayList<>();
        for (int i=0;i<rows.length();i++) {
            JSONObject value=rows.optJSONObject(i);
            if (value==null) continue;
            JSONObject track="track".equals(type)?value:type.isEmpty()?value.optJSONObject("track"):null;
            if (track!=null) tracks.add(track);
        }
        if (tracks.size()>1){
            a.button("播放本页 · "+tracks.size(),true,()->a.play(tracks,0,false));
            a.button("下载本页",false,()->enqueue(tracks));
        }
        int position=0;
        for (int i=0;i<rows.length();i++){
            JSONObject value=rows.optJSONObject(i);
            if (value==null) continue;
            String key=type.isEmpty()?value.keys().hasNext()?value.keys().next():"":type;
            JSONObject item=type.isEmpty()?value.optJSONObject(key):value;
            if (item==null) continue;
            if (key.equals("track")) {
                int index=position++;
                song(tracks,index,false,playlist);
            } else {
                String sub=Core.artists(item);
                if (sub.isEmpty()) {
                    int label=Arrays.asList(kinds).indexOf(key);
                    sub=label<0?"":labels[label];
                }
                a.row(Core.title(item),sub,key.equals("link")?null:item,()->detail(key,item));
            }
        }
    }
    void song(List<JSONObject> songs,int index,boolean offline,String playlist){
        JSONObject item=songs.get(index);
        LinearLayout row=a.row(Core.title(item),Core.artists(item),item,()->a.play(songs,index,offline));
        Runnable more=()->a.open(()->track(item,offline,playlist));
        TextView menu=a.text("•••",18,a.accent,true);
        menu.setContentDescription("歌曲操作");
        a.action(menu,0,20,more);
        row.addView(menu,a.p(60),a.p(72));
        row.setOnLongClickListener(v->{ more.run(); return true; });
    }
    private void enqueue(List<JSONObject> tracks){
        Downloads.enqueue(a,tracks,false);
        a.open(a::downloads);
    }
    private void detail(String kind,JSONObject item){
        if ("link".equals(kind)) {category(Core.title(item),Core.field(item,"path"));return;}
        if ("video".equals(kind)) {a.open(()->video(item));return;}
        String key="playlist".equals(kind) && item.optBoolean("isMix")?"mix":kind;
        a.open(()->{
            a.page(Core.title(item));
            a.column.addView(a.art(item,25),a.p(146),a.p(146));
            String identifier=id(item);
            if ("artist".equals(key)) {
                a.button("热门歌曲",true,()->list("热门歌曲","artist/top-tracks","track",null,"id",identifier));
                a.button("专辑",false,()->list("专辑","artist/albums","album",null,"id",identifier));
                a.button("MV",false,()->list("MV","artist/videos","video",null,"id",identifier));
                a.button("相似艺人",false,()->list("相似艺人","artist/similar","artist",null,"id",identifier));
                a.button("艺人电台",false,()->list("艺人电台","artist/radio","track",null,"id",identifier));
                like(key,item);
                a.fetch("artist",d->a.note(Core.field(d,"briefDesc")),"id",identifier);
            } else if ("album".equals(key)) {
                artists(item);
                like(key,item);
                a.fetch("album",d->items(d.getJSONArray("songs"),"track",null),"id",identifier);
            } else if ("playlist".equals(key) || "mix".equals(key)) {
                a.button("曲目",true,()->list("曲目",key+"/items","","mix".equals(key)?null:identifier,"id",identifier));
                a.button("播放全部",false,()->all(key,identifier,false));
                a.button("下载全部",false,()->all(key,identifier,true));
                if ("playlist".equals(key)) {
                    like(key,item);
                    a.button("删除歌单",false,()->a.confirm("删除这份歌单？",()->mutate("playlist/delete","id",identifier)));
                }
                a.fetch(key,d->a.note(Core.field(d,"description")),"id",identifier);
            }
        });
    }
    private void all(String kind,String identifier,boolean download) {
        a.open(()->{
            a.page(download?"下载全部":"播放全部");
            int epoch=a.generation;
            ArrayList<JSONObject> songs=new ArrayList<>();
            a.async(()->{
                int offset=0;
                while (epoch==a.activePage) {
                    JSONObject data=Core.get(kind+"/items","id",identifier,"limit","100","offset",String.valueOf(offset));
                    JSONArray rows=data.getJSONArray("items");
                    for (int i=0;i<rows.length();i++) {
                        JSONObject track=rows.getJSONObject(i).optJSONObject("track");
                        if (track!=null) songs.add(track);
                    }
                    int n=Math.max(rows.length(),data.optInt("loadedItems"));
                    offset+=n;
                    if (n==0 || offset>=data.optInt("total")) break;
                }
                return new JSONObject();
            },d->{
                if (songs.isEmpty()) {a.note("没有可用曲目");return;}
                a.onBackPressed();
                if (download) enqueue(songs); else a.play(songs,0,false);
            });
        });
    }
    private void artists(JSONObject item){
        JSONArray artists=item.optJSONArray("artists");
        if (artists==null) return;
        for (int i=0;i<artists.length();i++) {
            JSONObject artist=artists.optJSONObject(i);
            if (artist!=null) a.row(Core.title(artist),"艺人",artist,()->detail("artist",artist));
        }
    }
    void track(JSONObject item,boolean offline,String playlist) {
        a.page(Core.title(item));
        a.note(Core.artists(item));
        a.button("播放",true,()->a.play(Collections.singletonList(item),0,offline));
        a.button("下一首播放",false,()->{ if (a.music!=null) {a.music.insert(item);a.toast("已加入队列");} });
        if (Downloads.saved(item)!=null)
            a.button("删除下载",false,()->a.confirm("移除本机副本？",()->{Downloads.delete(item);a.onBackPressed();}));
        else a.button("下载",false,()->enqueue(Collections.singletonList(item)));
        like("track",item);
        a.button("加入歌单",false,()->a.open(()->choosePlaylist(item,0)));
        if (playlist!=null && !item.isNull("index"))
            a.button("从歌单移除",false,()->a.confirm("移除这首歌？",()->mutate("playlist/tracks/remove","id",playlist,
                "index",Core.field(item,"index"),"trackId",id(item))));
        a.button("歌曲电台",false,()->list("歌曲电台","track/radio","track",null,"id",id(item)));
        a.button("歌曲 Mix",false,()->a.open(()->{
            a.page("歌曲 Mix");
            a.fetch("track/mix",obj->items(obj.getJSONArray("tracks"),"track",null),"id",id(item));
        }));
        JSONObject album=item.optJSONObject("album");
        if (album!=null) a.row(Core.title(album),"专辑",album,()->detail("album",album));
        artists(item);
        a.note("目录音质  "+Core.quality(item));
    }
    private void like(String kind,JSONObject item){
        a.button("收藏管理",false,()->a.open(()->{
            a.page("收藏管理");
            a.fetch("liked/ids",data->{
                JSONArray ids=data.getJSONArray(kind+"s");
                boolean liked=false;
                for (int i=0;i<ids.length();i++) if (id(item).equals(ids.optString(i))) {liked=true;break;}
                String target=liked?"0":"1";
                a.button(liked?"取消收藏":"添加收藏",true,()->mutate("like","kind",kind,"id",id(item),"like",target));
            });
        }));
    }
    private void choosePlaylist(JSONObject track,int offset) {
        a.page("加入歌单");
        a.button("新建歌单",true,()->create(track));
        a.fetch("user/playlists",data->{
            JSONArray lists=data.getJSONArray("items");
            for (int i=0;i<lists.length();i++) {
                JSONObject list=lists.getJSONObject(i);
                a.row(Core.title(list),"",list,()->mutate("playlist/tracks","id",id(list),"trackIds",id(track)));
            }
            int n=Math.max(lists.length(),data.optInt("loadedItems"));
            if (n>0 && offset+n<data.optInt("total")) a.button("下一页",false,()->a.open(()->choosePlaylist(track,offset+n)));
        },"offset",String.valueOf(offset));
    }
    void create(JSONObject track){
        a.open(()->{
            a.page("新建歌单");
            EditText name=a.input("名称",()->{});
            EditText description=a.input("简介",()->{});
            a.button("创建",true,()->{
                if (name.length()==0) return;
                mutate("playlist/create","name",name.getText().toString(),"description",description.getText().toString(),
                    "trackIds",track==null?"":id(track));
            });
        });
    }
    void mutate(String route,String... args){
        a.open(()->{
            a.page("正在保存");
            a.async(()->Core.request(true,route,args),ok->{
                a.onBackPressed();a.onBackPressed();a.toast("已保存");
            });
        });
    }
    private void video(JSONObject item){
        a.page(Core.title(item));
        a.button("播放 MV",true,()->a.open(()->{
            a.page("MV");
            a.fetch("video/url",data->{
                if (a.music!=null) a.music.pause();
                VideoView v=new VideoView(a);
                MediaController controls=new MediaController(a);
                v.setMediaController(controls);
                v.setOnErrorListener((player,what,extra)->{a.toast("设备不支持此视频");return true;});
                a.add(v,198,10);
                v.setVideoPath(data.getString("url"));
                v.start();
            },"id",id(item));
        }));
        like("video",item);
        artists(item);
    }
}
