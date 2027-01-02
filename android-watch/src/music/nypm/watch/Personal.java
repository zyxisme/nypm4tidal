package music.nypm.watch;

import android.content.*;
import android.media.*;
import android.net.Uri;
import android.os.*;
import android.view.*;
import android.widget.*;
import org.json.*;
import java.util.*;

final class Personal {
    private final MainActivity a;
    private static final String[] QUALITY={"low","high","lossless","hires"};
    Personal(MainActivity activity){a=activity;}

    void account(){
        a.page("账号");
        a.button("设备授权",true,()->a.open(this::device));
        a.button("Hi-Res 登录",false,()->a.open(()->pkce(false)));
        a.button("官方 OAuth",false,()->a.open(this::official));
        a.fetch("account",account->{
            a.note(!account.optBoolean("loggedIn")?"未登录":
                account.optBoolean("canPlay")?"已登录 · 已获播放授权":"已登录 · 尚无播放授权");
            JSONArray methods=account.optJSONArray("logins");
            if (methods==null) return;
            for (int i=0;i<methods.length();i++) {
                String method=methods.getString(i);
                a.button("退出 "+method,false,()->a.confirm("退出这项授权？",()->{
                    if (a.music!=null) a.music.stopPlayback();
                    a.deck.clear();
                    a.catalog.mutate("auth/logout","login",method);
                }));
            }
        });
    }
    void browser(String raw) {
        Uri uri=Uri.parse(raw);
        if (!"https".equalsIgnoreCase(uri.getScheme())) {a.toast("无法打开授权页面");return;}
        try {a.startActivity(new Intent(Intent.ACTION_VIEW,uri).addCategory(Intent.CATEGORY_BROWSABLE));}
        catch (ActivityNotFoundException ex){a.toast("手表未安装可用浏览器");}
    }
    private void device(){
        a.page("设备授权");
        a.async(()->Core.request(true,"auth/device/start"),data->{
            a.add(a.text(data.getString("userCode"),37,a.accent,true),68,10);
            a.note(data.getString("verificationUri"));
            a.button("在本机打开",true,()->browser(Core.field(data,"verificationUriComplete")));
            TextView progress=a.text("等待授权",22,a.muted,false);
            a.add(progress,60,8);
            long end=SystemClock.elapsedRealtime()+data.optLong("expiresIn")*1000;
            poll(a.generation,data.getString("id"),data.optInt("interval",5),end,progress);
        });
    }
    private void poll(int epoch,String handle,int interval,long end,TextView progress) {
        Core.main.postDelayed(()->{
            if (epoch!=a.generation) return;
            if (SystemClock.elapsedRealtime()>=end) {progress.setText("已过期，请返回重试");return;}
            Core.workers.execute(()->{
                try {
                    JSONObject result=Core.get("auth/device/poll","id",handle);
                    Core.main.post(()->{
                        if (epoch!=a.generation) return;
                        switch(result.optString("status")){
                            case "done": a.onBackPressed(); break;
                            case "pending": case "slowDown":
                                poll(epoch,handle,result.optInt("interval",interval),end,progress);break;
                            default: progress.setText("授权未完成，请返回重试");
                        }
                    });
                } catch (Exception ex) {
                    Core.main.post(()->{ if (epoch==a.generation) poll(epoch,handle,interval+2,end,progress); });
                }
            });
        },Math.max(2,interval)*1000L);
    }
    private void official(){
        a.page("官方 OAuth");
        a.fetch("config",config->{
            if (config.optBoolean("hasOfficialApp")) {
                a.button("继续登录",true,()->a.open(()->pkce(true)));
                return;
            }
            a.note("仅适用于已注册的公共应用，无需填写密钥。");
            EditText app=a.input("公共应用标识",()->{});
            EditText redirect=a.input("已登记的回调",()->{});
            for (EditText field:new EditText[]{app,redirect}) {
                field.setSaveEnabled(false);
                field.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
            }
            a.button("保存到本机",false,()->{
                String uri=redirect.getText().toString().trim();
                if (app.length()==0 || Uri.parse(uri).getScheme()==null || uri.contains("?") || uri.contains("#")) {
                    a.toast("请核对应用配置"); return;
                }
                android.util.AtomicFile file=new android.util.AtomicFile(new java.io.File(Core.root,"public-app"));
                java.io.FileOutputStream out=null;
                try {
                    JSONArray data=new JSONArray().put(app.getText().toString().trim()).put(uri);
                    out=file.startWrite();
                    out.write(data.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8));
                    file.finishWrite(out);
                    app.setText("");redirect.setText("");
                    a.note("已保存。请彻底关闭应用并重新启动后登录。");
                } catch (Exception e) { if (out!=null) file.failWrite(out); a.toast("保存失败"); }
            });
        });
    }
    private void pkce(boolean official){
        a.page(official?"官方 OAuth":"Hi-Res");
        a.async(()->Core.request(true,official?"auth/official/start":"auth/hires/start"),data->{
            a.button("打开系统浏览器",true,()->browser(Core.field(data,"loginUrl")));
            a.note("完成授权后，返回并粘贴回调");
            EditText value=a.input("授权结果",()->{});
            value.setInputType(android.text.InputType.TYPE_CLASS_TEXT|android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD);
            value.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
            value.setSaveEnabled(false);
            a.button("完成登录",false,()->{
                String input=value.getText().toString().trim();
                if (input.isEmpty()) return;
                value.setText("");
                a.catalog.mutate(official?"auth/official/complete":"auth/hires/complete","id",Core.field(data,"id"),"redirectUrl",input);
            });
        });
    }
    void outputs(){
        a.page("音频输出");
        Playback service=a.music;
        if (service==null) return;
        a.button("本机 · 系统默认",true,()->output(service,null));
        a.button("连接路由器",false,()->a.open(()->{
            a.page("路由器播放");
            a.note("仅支持可信 HTTPS，连接资料只在内存中使用。已下载页面仍在本机播放。");
            EditText endpoint=a.input("控制服务",()->{});
            EditText key=a.input("控制密钥",()->{});
            key.setInputType(android.text.InputType.TYPE_CLASS_TEXT|android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD);
            for (EditText e:new EditText[]{endpoint,key}) {
                e.setSaveEnabled(false);
                e.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
            }
            a.button("切换播放目标",true,()->{
                try {
                    Remote remote=new Remote(service,endpoint.getText().toString().trim(),key.getText().toString().trim());
                    service.target(remote);
                    endpoint.setText(""); key.setText("");
                    a.onBackPressed(); a.toast("下次在线播放使用路由器");
                } catch(Exception ex){a.toast("请检查连接配置");}
            });
        }));
        AudioDeviceInfo[] devices=a.getSystemService(AudioManager.class).getDevices(AudioManager.GET_DEVICES_OUTPUTS);
        int number=0;
        for (AudioDeviceInfo device:devices) {
            String type;
            switch(device.getType()){
                case AudioDeviceInfo.TYPE_BLUETOOTH_A2DP: type="蓝牙音频";break;
                case AudioDeviceInfo.TYPE_BUILTIN_SPEAKER:type="扬声器";break;
                case AudioDeviceInfo.TYPE_USB_HEADSET:case AudioDeviceInfo.TYPE_WIRED_HEADPHONES:type="耳机";break;
                default: continue;
            }
            a.button(type+" · "+(++number),false,()->output(service,device));
        }
        a.note("切换请求由系统决定，不代表独占输出");
    }
    private void output(Playback service,AudioDeviceInfo device){
        if (Core.prefs.getBoolean("remoteSelected",false)) service.target(null);
        a.toast(service.prefer(device)?"已请求切换":"系统未接受切换");
    }
    private void choose(String label,String key,String initial,String... values) {
        String selected=Core.prefs.getString(key,initial);
        a.row(label,selected,null,()->a.open(()->{
            a.page(label);
            for (String option:values) a.button(option,option.equals(selected),()->{
                Core.prefs.edit().putString(key,option).apply();
                a.onBackPressed();
            });
        }));
    }
    private void toggle(String label,String key,boolean fallback){
        boolean value=Core.prefs.getBoolean(key,fallback);
        a.button(label+(value?" · 开":" · 关"),false,()->{
            Core.prefs.edit().putBoolean(key,!value).apply();a.redraw();
        });
    }
    void settings(){
        a.page("设置");
        choose("外观","theme","深色","深色","浅色","自动");
        choose("播放音质","quality","high",QUALITY);
        choose("下载音质","downloadQuality","lossless",QUALITY);
        toggle("优先本地音频","local",true);
        int current=Core.prefs.getInt("concurrency",3);
        a.row("同时下载",current+" 首",null,()->a.open(()->{
            a.page("同时下载");
            for (int i=1;i<=5;i++) {
                int n=i;
                a.button(n+" 首",n==current,()->{
                    Core.prefs.edit().putInt("concurrency",n).apply();
                    Downloads.pump(); a.onBackPressed();
                });
            }
        }));
        a.button("歌词偏好",false,()->a.open(this::lyricsSettings));
        a.button("音频输出",false,()->a.open(this::outputs));
        a.button("账号管理",false,()->a.open(this::account));
    }
    private void lyricsSettings(){
        a.page("歌词偏好");
        a.note("点按来源移到首位");
        ArrayList<String> sources=new ArrayList<>(Arrays.asList(Core.sources()));
        String[] names={"TIDAL","网易云音乐","QQ 音乐","LRCLIB"};
        for (String src:sources) {
            int idx=Arrays.asList(Core.SOURCES).indexOf(src);
            if (idx<0) continue;
            a.button(names[idx],sources.indexOf(src)==0,()->{
                sources.remove(src); sources.add(0,src);
                Core.prefs.edit().putString("sources",String.join(",",sources)).apply();
                a.deck.clear(); a.redraw();
            });
        }
        int px=Core.prefs.getInt("font",29);
        a.button("字号 · "+px,false,()->{
            Core.prefs.edit().putInt("font",px==29?34:px==34?24:29).apply();a.redraw();
        });
        toggle("显示翻译","translation",true);
        toggle("显示注音","romaji",false);
        toggle("时间标记","clock",false);
    }
    void downloads(){
        a.page("已下载");
        List<Downloads.Task> tasks=Downloads.pending();
        for (Downloads.Task task:tasks) {
            LinearLayout row=a.row(Core.title(task.track),task.status,task.track,()->{
                if (task.failed) Downloads.enqueue(a,Collections.singletonList(task.track),task.lyricsOnly);
                else a.confirm("取消这个任务？",()->Downloads.cancel(task));
            });
            row.setOnLongClickListener(v->{Downloads.cancel(task);return true;});
        }
        a.refresh=a::redraw;
        ArrayList<JSONObject> tracks=new ArrayList<>();
        a.async(()->{tracks.addAll(Downloads.tracks());return new JSONObject();},
            unused->downloadList(tasks,tracks));
    }
    private void downloadList(List<Downloads.Task> tasks,ArrayList<JSONObject> tracks) {
        if (tracks.isEmpty() && tasks.isEmpty()) {a.note("还没有下载");return;}
        if (!tracks.isEmpty()) {
            a.button("离线播放 · "+tracks.size(),true,()->a.play(tracks,0,true));
            a.button("分类与排序",false,()->a.open(this::sort));
            a.button("补下缺失歌词",false,()->Downloads.enqueue(a,tracks,true));
        }
        a.button("清空下载",false,()->a.confirm("删除所有下载及任务？",Downloads::clear));
        downloadSongs(tracks,0);
    }
    private void downloadSongs(List<JSONObject> tracks,int offset) {
        for (int i=offset;i<Math.min(tracks.size(),offset+30);i++) a.catalog.song(tracks,i,true,null);
        if (offset+30<tracks.size()) a.button("下一页",false,()->a.open(()->{
            a.page("已下载");
            downloadSongs(tracks,offset+30);
        }));
    }
    private void sort(){
        a.page("分类与排序");
        choose("排序方式","sort","日期","日期","歌名","专辑","艺人","大小");
        toggle("升序","ascending",false);
        a.button("按艺人",false,()->group(true));
        a.button("按专辑",false,()->group(false));
    }
    private void group(boolean artist) {
        a.open(()->{
            a.page(artist?"艺人":"专辑");
            Map<String,List<JSONObject>> groups=new LinkedHashMap<>();
            for (JSONObject item:Downloads.tracks()){
                String name=artist?Core.artists(item):Core.title(item.optJSONObject("album"));
                groups.computeIfAbsent(name,k->new ArrayList<>()).add(item);
            }
            for (Map.Entry<String,List<JSONObject>> entry:groups.entrySet()){
                List<JSONObject> group=entry.getValue();
                a.row(entry.getKey(),group.size()+" 首",group.get(0),()->a.open(()->{
                    a.page(entry.getKey());
                    downloadSongs(group,0);
                }));
            }
        });
    }
}
