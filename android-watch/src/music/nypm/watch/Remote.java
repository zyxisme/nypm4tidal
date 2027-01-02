package music.nypm.watch;

import org.json.*;
import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.*;

/** Optional LuCI output. Connection details never enter the queue or preferences. */
final class Remote {
    private static final ExecutorService wire=Executors.newSingleThreadExecutor();
    private final String base;
    private final String secret;
    private final Playback owner;
    private volatile int epoch;
    private boolean running,started;
    private int missed;
    private long id;
    int time,length;
    boolean playing;

    Remote(Playback service,String endpoint,String key) throws Exception {
        URI uri=new URI(endpoint);
        if (!"https".equals(uri.getScheme()) || uri.getHost()==null || uri.getUserInfo()!=null ||
            uri.getRawQuery()!=null || uri.getRawFragment()!=null || key.isEmpty()) throw new IOException();
        base=endpoint.replaceFirst("/+$","");
        secret=key;
        owner=service;
    }
    private JSONObject call(String path,JSONObject data) throws Exception {
        HttpURLConnection conn=Core.connect(base+path);
        conn.setInstanceFollowRedirects(false);
        conn.setConnectTimeout(7000);
        conn.setReadTimeout(9000);
        conn.setRequestProperty("x-nypm4tidal-token",secret);
        try {
            if (data!=null) {
                conn.setRequestMethod("POST");
                conn.setDoOutput(true);
                conn.setRequestProperty("Content-Type","application/json");
                try (OutputStream out=conn.getOutputStream()) {
                    out.write(data.toString().getBytes(StandardCharsets.UTF_8));
                }
            }
            if (conn.getResponseCode()!=200) throw new IOException();
            try (InputStream in=conn.getInputStream();ByteArrayOutputStream out=new ByteArrayOutputStream()) {
                byte[] bytes=new byte[2048];
                int n;
                while ((n=in.read(bytes))!=-1) {
                    if (out.size()+n>65536) throw new IOException();
                    out.write(bytes,0,n);
                }
                return new JSONObject(out.toString("UTF-8"));
            }
        } finally {conn.disconnect();}
    }
    private void send(String what,double value) throws Exception {
        JSONObject command=new JSONObject().put("action",what);
        if (value>=0) command.put("value",value);
        if (!call("/api/control",command).optBoolean("ok")) throw new IOException();
    }
    void start(JSONObject song,int offset){
        int gen=++epoch;
        id=song.optLong("id");
        length=song.optInt("duration")*1000;
        time=offset;
        missed=0;
        started=playing=false;
        running=true;
        wire.execute(()->{
            if (gen!=epoch) return;
            try {
                JSONObject cmd=new JSONObject().put("trackId",song.getLong("id"))
                    .put("title",Core.title(song)).put("quality",Core.prefs.getString("quality","high"));
                if (!call("/api/play",cmd).optBoolean("playing")) throw new IOException();
                if (offset>0 && gen==epoch) send("seek",offset/1000.0);
                poll(gen);
            } catch(Exception ex){fail(gen);}
        });
    }
    void control(String action,int value){
        int gen=++epoch;
        wire.execute(()->{
            if (gen!=epoch) return;
            try {
                send(action,value<0?-1:value/1000.0);
                poll(gen);
            } catch (Exception ex){fail(gen);}
        });
    }
    void stop(){
        epoch++;
        playing=false;
        if (!running) return;
        running=false;
        long old=id;
        wire.execute(()->{
            try {
                if (call("/api/status",null).optLong("currentTrack")==old) send("stop",-1);
            } catch(Exception ignored) {Core.main.post(()->owner.remoteStopWarning());}
        });
    }
    private void fail(int gen){
        Core.main.post(()->{ if (gen==epoch) owner.remoteError(); });
    }
    private void poll(int gen) {
        if (gen!=epoch) return;
        try {
            JSONObject data=call("/api/status",null);
            JSONObject mpd=data.getJSONObject("mpd");
            if (data.optLong("currentTrack")!=id || !mpd.optBoolean("reachable")) throw new IOException();
            Core.main.post(()->{
                if (gen!=epoch) return;
                String state=mpd.optString("state");
                if ("stop".equals(state)) {
                    if (started) owner.step(1,true);
                    else owner.remoteError();
                    return;
                }
                missed=0;
                boolean changed=!started || playing!=state.equals("play");
                started=true;
                playing=state.equals("play");
                time=(int)(1000*mpd.optDouble("elapsed",time/1000.0));
                length=(int)(1000*mpd.optDouble("duration",length/1000.0));
                if (changed) owner.remoteReady();
                schedule(gen);
            });
        } catch (Exception ex) {
            Core.main.post(()->{
                if (gen!=epoch) return;
                if (++missed>=3) owner.remoteError();
                else schedule(gen);
            });
        }
    }
    private void schedule(int gen){
        Core.main.postDelayed(()->{if (gen==epoch) wire.execute(()->poll(gen));},1500);
    }
}
