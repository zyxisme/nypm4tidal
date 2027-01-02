package music.nypm.watch;

import android.app.*;
import android.content.*;
import android.media.*;
import android.media.session.*;
import android.os.*;
import android.util.AtomicFile;
import org.json.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.*;

public final class Playback extends Service {
    final class Local extends Binder { Playback service() { return Playback.this; } }
    final ArrayList<JSONObject> queue = new ArrayList<>();
    final Order order = new Order();
    private final ExecutorService io = Executors.newSingleThreadExecutor();
    private final ExecutorService resolver = Executors.newFixedThreadPool(2);
    private MediaPlayer audio;
    private AudioDeviceInfo output;
    private Remote target, remote;
    void target(Remote selected) {
        stopPlayback();
        target=selected;
        Core.prefs.edit().putBoolean("remoteSelected",selected!=null).apply();
    }
    void remoteReady(){
        loading=false; ready=true;
        quality="路由器播放";
        Core.main.removeCallbacks(checkpoint);
        if (playing()) {
            foreground();
            Core.main.postDelayed(checkpoint,15000);
        }
        publish();
    }
    void remoteStopWarning() {
        android.widget.Toast.makeText(this,"未确认路由器停止，请检查设备",android.widget.Toast.LENGTH_LONG).show();
    }
    void remoteError() {
        error="路由器连接失败";
        releaseSource();
        publish();
    }
    boolean prefer(AudioDeviceInfo device) {
        if (audio!=null && !audio.setPreferredDevice(device)) return false;
        output=device;
        return true;
    }
    private MediaSession session;
    private AudioManager sound;
    private AudioFocusRequest focus;
    private Transport pending;
    private File fragment;
    private AtomicFile state;
    private int resumeMs, queuedNext;
    private boolean reduced;
    private boolean resumeOnGain, foreground, ready;
    boolean loading, localOnly, usingLocal;
    String error="", quality="";
    private static final String CHANNEL = "播放";
    private static final int NOTICE = 4;

    @Override public IBinder onBind(Intent i) { return new Local(); }
    @Override public void onCreate() {
        super.onCreate();
        Core.init(this);
        sound = getSystemService(AudioManager.class);
        order.repeat = Core.prefs.getInt("repeat",0);
        order.shuffle = Core.prefs.getBoolean("shuffle",false);
        order.reverse = Core.prefs.getBoolean("reverse",false);
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(attributes()).setOnAudioFocusChangeListener(change -> {
                if (change==AudioManager.AUDIOFOCUS_GAIN) {
                    if (resumeOnGain) play();
                } else {
                    if (remote!=null) return;
                    if (playing() && change!=AudioManager.AUDIOFOCUS_LOSS) {
                        audio.pause();
                        resumeOnGain=true;
                        save();
                        publish();
                    } else pause();
                }
            }, Core.main).build();
        session = new MediaSession(this,"nypm4tidal");
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay(){ play(); }
            @Override public void onPause(){ pause(); }
            @Override public void onSkipToNext(){ step(1,false); }
            @Override public void onSkipToPrevious(){ step(-1,false); }
            @Override public void onSeekTo(long ms){ seek((int)ms); }
            @Override public void onStop(){ stopPlayback(); }
        });
        IntentFilter unplug = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT>=33) registerReceiver(noisy,unplug,RECEIVER_NOT_EXPORTED);
        else registerReceiver(noisy,unplug);
        state=new AtomicFile(new File(getFilesDir(),"queue"));
        restore();
        publish();
    }
    private final BroadcastReceiver noisy = new BroadcastReceiver() {
        public void onReceive(Context c, Intent i) { if (remote==null) pause(); }
    };
    private AudioAttributes attributes() {
        return new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build();
    }
    private void restore() {
        try {
            JSONObject data = new JSONObject(new String(state.readFully(),StandardCharsets.UTF_8));
            JSONArray items = data.getJSONArray("queue");
            for (int i=0;i<items.length();i++) queue.add(items.getJSONObject(i));
            order.select(Math.max(0,Math.min(queue.size()-1,data.optInt("index"))));
            resumeMs=data.optInt("position");
            localOnly=data.optBoolean("local");
            queuedNext=Math.max(0,Math.min(data.optInt("queuedNext"),queue.size()-order.index-1));
        } catch (Exception ignored) { queue.clear(); }
    }
    private void save() {
        ArrayList<JSONObject> snapshot = new ArrayList<>(queue);
        int ms=position(), index=order.index, next=queuedNext;
        boolean offline=localOnly;
        io.execute(() -> {
            FileOutputStream out=null;
            try {
                byte[] bytes=new JSONObject().put("queue",new JSONArray(snapshot)).put("index",index)
                    .put("position",ms).put("local",offline).put("queuedNext",next).toString().getBytes(StandardCharsets.UTF_8);
                out=state.startWrite();
                out.write(bytes);
                state.finishWrite(out);
            } catch (Exception ex) { if (out!=null) state.failWrite(out); }
        });
    }
    private final Runnable checkpoint = new Runnable() {
        public void run() {
            if (playing()) { save(); Core.main.postDelayed(this,15000); }
        }
    };
    private Notification notification() {
        Notification.Builder n=Core.notification(this,CHANNEL,Core.title(current()));
        n.setStyle(new Notification.MediaStyle().setMediaSession(session.getSessionToken())
            .setShowActionsInCompactView(0,1,2));
        String[] labels={"上一首",playing()?"暂停":"播放","下一首"};
        int[] icons={android.R.drawable.ic_media_previous,
            playing()?android.R.drawable.ic_media_pause:android.R.drawable.ic_media_play,
            android.R.drawable.ic_media_next};
        for (int i=0;i<3;i++) {
            Intent action=new Intent(this,Playback.class).setAction("control"+i);
            n.addAction(new Notification.Action.Builder(icons[i],labels[i],
                PendingIntent.getService(this,i,action,PendingIntent.FLAG_IMMUTABLE)).build());
        }
        return n.build();
    }
    @Override public int onStartCommand(Intent i,int flags,int id) {
        String action=i==null?"":i.getAction();
        if ("control0".equals(action)) step(-1,false);
        else if ("control1".equals(action)) toggle();
        else if ("control2".equals(action)) step(1,false);
        else if (!foreground) {
            startForeground(NOTICE,notification()); foreground=true;
            if (!loading && !playing()) publish();
        }
        return START_NOT_STICKY;
    }
    private void foreground() {
        if (!foreground) {
            startForegroundService(new Intent(this,Playback.class));
            startForeground(NOTICE,notification());
            foreground=true;
        }
    }
    private void publish() {
        JSONObject item=current();
        session.setActive(item!=null && (loading || ready));
        if (item!=null) {
            session.setMetadata(new MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE,Core.title(item))
                .putString(MediaMetadata.METADATA_KEY_ARTIST,Core.artists(item))
                .putLong(MediaMetadata.METADATA_KEY_DURATION,duration()).build());
        }
        int status=loading?PlaybackState.STATE_BUFFERING:playing()?PlaybackState.STATE_PLAYING:
            ready?PlaybackState.STATE_PAUSED:PlaybackState.STATE_STOPPED;
        session.setPlaybackState(new PlaybackState.Builder()
            .setActions(PlaybackState.ACTION_PLAY_PAUSE|PlaybackState.ACTION_PLAY|PlaybackState.ACTION_PAUSE|
                PlaybackState.ACTION_SKIP_TO_NEXT|PlaybackState.ACTION_SKIP_TO_PREVIOUS|
                PlaybackState.ACTION_STOP|PlaybackState.ACTION_SEEK_TO)
            .setState(status,position(),playing()?1:0).build());
        if (foreground) {
            if (loading || playing()) startForeground(NOTICE,notification());
            else {
                stopForeground(STOP_FOREGROUND_REMOVE);
                foreground=false;
                if (ready) getSystemService(NotificationManager.class).notify(NOTICE,notification());
                stopSelf();
            }
        }
        Core.changed();
    }
    JSONObject current(){ return queue.isEmpty()?null:queue.get(order.index); }
    boolean playing(){ return ready && (remote!=null ? remote.playing : audio.isPlaying()); }
    int duration(){ return ready?(remote!=null?remote.length:Math.max(0,audio.getDuration())):current()==null?0:current().optInt("duration")*1000; }
    int position(){ return ready?(remote!=null?remote.time:audio.getCurrentPosition()):resumeMs; }
    void seek(int ms){
        resumeMs=Math.max(0,Math.min(duration(),ms));
        if (remote!=null && ready) remote.control("seek",resumeMs);
        else if (ready) audio.seekTo(resumeMs);
        publish();
    }
    void toggle(){ if (playing() || loading) pause(); else play(); }
    void pause() {
        resumeOnGain=false;
        if (loading) releaseSource();
        if (remote!=null) {
            remote.control("pause",-1);
            return;
        }
        if (playing()) audio.pause();
        sound.abandonAudioFocusRequest(focus);
        Core.main.removeCallbacks(checkpoint);
        save();
        publish();
    }
    void stopPlayback() {
        releaseSource();
        resumeMs=0;
        sound.abandonAudioFocusRequest(focus);
        save();
        publish();
        getSystemService(NotificationManager.class).cancel(NOTICE);
    }
    void play() {
        if (current()==null || loading || playing()) return;
        if (!ready) { load(); return; }
        resumeOnGain=false;
        foreground();
        if (remote!=null) { remote.control("play",-1); return; }
        if (sound.requestAudioFocus(focus)!=AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            error="未获得音频焦点"; publish(); return;
        }
        error="";
        audio.start();
        Core.main.removeCallbacks(checkpoint);
        Core.main.postDelayed(checkpoint,15000);
        publish();
    }
    void start(List<JSONObject> items,int at,boolean offline) {
        if (at<0 || at>=items.size()) return;
        ArrayList<JSONObject> copy=new ArrayList<>(items);
        queue.clear(); queue.addAll(copy);
        localOnly=offline;
        select(at);
    }
    void insert(JSONObject track) {
        if (queue.isEmpty()) { start(Collections.singletonList(track),0,false); return; }
        queue.add(order.index+1,track);
        queuedNext++;
        save(); Core.changed();
    }
    void remove(int at) {
        if (at<0 || at>=queue.size()) return;
        if (at>order.index && at<=order.index+queuedNext) queuedNext--;
        queue.remove(at);
        if (queue.isEmpty()) { order.select(0); stopPlayback(); return; }
        if (at==order.index) select(Math.min(at,queue.size()-1));
        else { if (at<order.index) order.select(order.index-1); save(); Core.changed(); }
    }
    void select(int index) {
        order.select(index);
        queuedNext=0;
        resumeMs=0;
        load();
    }
    void step(int direction,boolean ended) {
        int next;
        if (queuedNext>0 && direction>0 && !(ended && order.repeat==2)) {
            next=order.index+1;
            queuedNext--;
            order.select(next);
        } else {
            next=order.next(queue.size(),direction,ended);
            if (direction<0) queuedNext=0;
        }
        if (next<0) { stopPlayback(); return; }
        order.index=next;
        resumeMs=0;
        load();
    }
    private void releaseSource() {
        Core.main.removeCallbacks(checkpoint);
        if (remote!=null) { remote.stop(); remote=null; }
        if (pending!=null) pending.cancel();
        pending=null;
        resumeOnGain=ready=loading=false;
        sound.abandonAudioFocusRequest(focus);
        if (audio!=null) { audio.release(); audio=null; }
        if (fragment!=null) { fragment.delete(); fragment=null; }
    }
    private void load() { load(false); }
    private void load(boolean fallback) {
        releaseSource();
        reduced=fallback;
        JSONObject track=current();
        if (track==null) return;
        loading=true;
        quality=error="";
        usingLocal=false;
        foreground();
        save();
        publish();
        if (!localOnly && Core.prefs.getBoolean("remoteSelected",false)) {
            if (target==null) {
                loading=false;
                error="请重新连接路由器或选择本机";
                publish();
            } else {
                remote=target;
                remote.start(track,resumeMs);
            }
            return;
        }
        Transport job=pending=new Transport();
        boolean offline=localOnly;
        resolver.execute(() -> {
            File temp=null;
            try {
                String id=track.getString("id");
                JSONObject local=Downloads.saved(track);
                if (offline || (!fallback && local!=null && Core.prefs.getBoolean("local",true))) {
                    if (local==null) throw new IOException();
                    prepare(job,Downloads.audioFile(track).getPath(),Core.field(local,"quality"),null,true);
                    return;
                }
                JSONObject media=Core.get("playback","id",id,"quality",fallback?"high":Core.prefs.getString("quality","high"));
                String url=Core.field(media,"url");
                if (url.isEmpty()) {
                    temp=File.createTempFile("fragment",".mp4",getCacheDir());
                    job.copy(media,temp);
                    url=temp.getPath();
                }
                prepare(job,url,Core.quality(media),temp,false);
            } catch (Exception ex) {
                if (temp!=null) temp.delete();
                Core.main.post(() -> fail(job,offline?"本地音频不可用":"无法播放，请检查授权或网络"));
            }
        });
    }
    private void prepare(Transport job,String source,String info,File temp,boolean offline) {
        Core.main.post(() -> {
            if (job!=pending) { if (temp!=null) temp.delete(); return; }
            fragment=temp;
            usingLocal=offline;
            MediaPlayer player=audio=new MediaPlayer();
            try {
                player.setWakeMode(this,PowerManager.PARTIAL_WAKE_LOCK);
                player.setAudioAttributes(attributes());
                if (output!=null) player.setPreferredDevice(output);
                player.setOnPreparedListener(p -> {
                    if (pending!=job) return;
                    ready=true; loading=false;
                    quality=info;
                    if (resumeMs>0) p.seekTo(resumeMs);
                    play();
                });
                player.setOnCompletionListener(p -> { if (pending==job) step(1,true); });
                player.setOnErrorListener((p,a,b) -> {
                    if (pending==job && !ready && !reduced && !localOnly &&
                        (usingLocal || !"high".equals(Core.prefs.getString("quality","high")))) {
                        load(true);
                    } else fail(job,"设备无法解码或音源中断");
                    return true;
                });
                player.setDataSource(source);
                player.prepareAsync();
            } catch (Exception ex) { fail(job,"音源不可用"); }
        });
    }
    private void fail(Transport job,String reason) {
        if (pending!=job) return;
        error=reason;
        releaseSource();
        sound.abandonAudioFocusRequest(focus);
        publish();
    }
    @Override public void onDestroy() {
        save();
        releaseSource();
        unregisterReceiver(noisy);
        sound.abandonAudioFocusRequest(focus);
        session.release();
        getSystemService(NotificationManager.class).cancel(NOTICE);
        io.shutdown(); resolver.shutdown();
        super.onDestroy();
    }
}
