package music.nypm.watch;

import android.app.*;
import android.content.*;
import android.graphics.Bitmap;
import android.os.IBinder;
import android.util.AtomicFile;
import org.json.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.*;

public final class Downloads extends Service {
    private static final int NOTICE=5;
    private static Downloads service;
    private static final LinkedHashMap<Long,Task> tasks=new LinkedHashMap<>();
    private static final ExecutorService transfers=Executors.newFixedThreadPool(5);
    private static final ExecutorService extras=Executors.newFixedThreadPool(5);
    private static final Object commit=new Object();
    private static int running;
    private static boolean restored;

    static final class Task {
        final JSONObject track;
        final long id;
        final boolean lyricsOnly;
        final Transport transfer=new Transport();
        String status="等待中";
        boolean started, failed;
        Task(JSONObject track,boolean lyricsOnly) {
            this.track=track;
            this.lyricsOnly=lyricsOnly;
            id=track.optLong("id");
        }
    }
    static File library(){ return new File(Core.root,"downloads"); }
    static File folder(JSONObject t){ return new File(library(),String.valueOf(t.optLong("id"))); }
    static File audioFile(JSONObject t){ return new File(folder(t),"audio"); }
    static File coverFile(JSONObject t){
        return t.has("artists") && t.has("album") ? new File(folder(t),"art") : null;
    }
    private static File journal(long id){ return new File(library(),id+".job"); }
    private static JSONObject read(File path) {
        try {
            return new JSONObject(new String(new AtomicFile(path).readFully(),StandardCharsets.UTF_8));
        } catch (Exception ignored) { return null; }
    }
    private static void write(File path,JSONObject value) throws IOException {
        AtomicFile file=new AtomicFile(path);
        FileOutputStream out=file.startWrite();
        try {
            out.write(value.toString().getBytes(StandardCharsets.UTF_8));
            file.finishWrite(out);
        } catch (IOException e) { file.failWrite(out); throw e; }
    }
    static JSONObject saved(JSONObject track) {
        return audioFile(track).length()>0 ? read(new File(folder(track),"meta")) : null;
    }
    static JSONArray lyrics(JSONObject track,String source) {
        JSONObject data=read(new File(folder(track),source+".lyrics"));
        return data==null ? null : data.optJSONArray("lines");
    }
    static ArrayList<JSONObject> tracks() {
        ArrayList<JSONObject> items=new ArrayList<>();
        File[] files=library().listFiles();
        if (files!=null) for (File dir : files) {
            if (!dir.isDirectory() || !dir.getName().matches("[0-9]+")) continue;
            JSONObject meta=read(new File(dir,"meta"));
            JSONObject track=meta==null?null:meta.optJSONObject("track");
            if (track!=null && audioFile(track).length()>0) items.add(track);
        }
        String sort=Core.prefs.getString("sort","日期");
        Comparator<JSONObject> compare;
        switch (sort) {
            case "歌名": compare=Comparator.comparing(Core::title); break;
            case "艺人": compare=Comparator.comparing(Core::artists); break;
            case "专辑": compare=Comparator.comparing(t->Core.title(t.optJSONObject("album"))); break;
            case "大小": compare=Comparator.comparingLong(t->audioFile(t).length()); break;
            default: compare=Comparator.comparingLong(t->audioFile(t).lastModified());
        }
        items.sort(Core.prefs.getBoolean("ascending",false)?compare:compare.reversed());
        return items;
    }
    static List<Task> pending() {
        if (!restored) {
            restored=true;
            File[] files=library().listFiles();
            if (files!=null) for (File file:files) {
                if (file.getName().startsWith(".part")) { erase(file); continue; }
                if (!file.getName().endsWith(".job")) continue;
                JSONObject track=read(file);
                if (track==null || saved(track)!=null) { file.delete(); continue; }
                Task task=new Task(track,false);
                task.status="已中断 · 点按重试";
                task.failed=true;
                tasks.put(task.id,task);
            }
        }
        return new ArrayList<>(tasks.values());
    }
    static void enqueue(Context context,List<JSONObject> items,boolean lyricsOnly) {
        pending();
        boolean added=false;
        for (JSONObject t:items) {
            Task task=new Task(t,lyricsOnly);
            Task existing=tasks.get(task.id);
            if (task.id<=0 || (existing!=null && !existing.failed)) continue;
            if ((saved(t)!=null)!=lyricsOnly) continue;
            tasks.put(task.id,task);
            added=true;
        }
        if (added) {
            if (service==null) context.startForegroundService(new Intent(context,Downloads.class));
            else pump();
            Core.changed();
        }
    }
    static void cancel(Task task) {
        if (tasks.get(task.id)!=task) return;
        synchronized(commit) {
            task.transfer.cancel();
            tasks.remove(task.id);
            journal(task.id).delete();
        }
        Core.changed();
    }
    private static void erase(File file) {
        File[] files=file.listFiles();
        if (files!=null) for (File child:files) child.delete();
        file.delete();
    }
    static void delete(JSONObject item) {
        Task task=tasks.get(item.optLong("id"));
        if (task!=null) cancel(task);
        synchronized(commit) { erase(folder(item)); }
        Core.changed();
    }
    static void clear() {
        for (Task task:pending()) cancel(task);
        synchronized(commit) {
            File[] files=library().listFiles();
            if (files!=null) for (File f:files) if (!f.getName().startsWith(".part")) erase(f);
        }
        Core.changed();
    }
    @Override public IBinder onBind(Intent intent) { return null; }
    @Override public int onStartCommand(Intent intent,int flags,int id) {
        service=this;
        startForeground(NOTICE,Core.notification(this,"下载","正在保存到手表").build());
        pump();
        return START_NOT_STICKY;
    }
    @Override public void onDestroy(){ if (service==this) service=null; super.onDestroy(); }
    @Override public void onTimeout(int startId,int type) {
        for (Task task:pending()) task.transfer.cancel();
        stopSelf();
    }
    static void pump() {
        if (service==null) return;
        int limit=Math.max(1,Math.min(5,Core.prefs.getInt("concurrency",3)));
        for (Task task:tasks.values()) {
            if (running>=limit) break;
            if (task.started || task.failed) continue;
            task.started=true;
            running++;
            task.status=task.lyricsOnly?"补下歌词":"下载音频";
            transfers.execute(() -> runTask(task));
        }
        if (running==0) {
            service.stopForeground(STOP_FOREGROUND_REMOVE);
            service.stopSelf();
            service=null;
        }
        Core.changed();
    }
    private static void runTask(Task task) {
        File tmp=null;
        boolean done=false;
        try {
            File root=library();
            root.mkdirs();
            tmp=java.nio.file.Files.createTempDirectory(root.toPath(),".part").toFile();
            if (!task.lyricsOnly) {
                synchronized(commit) {
                    if (task.transfer.canceled) return;
                    write(journal(task.id),task.track);
                }
                JSONObject media=Core.get("playback","id",Long.toString(task.id),
                    "quality",Core.prefs.getString("downloadQuality","lossless"));
                task.transfer.copy(media,new File(tmp,"audio"));
                write(new File(tmp,"meta"),new JSONObject().put("track",task.track)
                    .put("quality",Core.quality(media)));
                Core.main.post(() -> { task.status="保存歌词与封面"; Core.changed(); });
            }
            boolean alreadyComplete=optional(task,tmp);
            synchronized(commit) {
                if (task.transfer.canceled) return;
                File target=folder(task.track);
                if (task.lyricsOnly) {
                    if (saved(task.track)==null) return;
                    File[] files=tmp.listFiles();
                    if (files==null || (files.length==0 && !alreadyComplete)) throw new IOException();
                    for (File file:files) {
                        File dest=new File(target,file.getName());
                        if (!dest.exists() && !file.renameTo(dest)) throw new IOException();
                    }
                } else if (!tmp.renameTo(target)) throw new IOException();
                journal(task.id).delete();
                done=true;
            }
        } catch (Exception ignored) {
            // Leave an interrupted-task record, never promote an incomplete audio file.
        } finally {
            if (tmp!=null) erase(tmp);
            boolean success=done;
            Core.main.post(() -> {
                running--;
                if (tasks.get(task.id)==task) {
                    if (success) tasks.remove(task.id);
                    else { task.failed=true; task.status="未完成 · 点按重试"; }
                }
                pump();
            });
        }
    }
    private static boolean optional(Task task,File tmp) throws Exception {
        List<Callable<Object>> jobs=new ArrayList<>();
        for (String source:Core.SOURCES) {
            if (task.lyricsOnly && lyrics(task.track,source)!=null) continue;
            jobs.add(() -> {
                if (task.transfer.canceled) return null;
                JSONObject result=Core.get("lyric","id",Long.toString(task.id),"source",source);
                return result.getJSONArray("lines").length()>0 ? new Object[]{source,result}:null;
            });
        }
        if (!task.lyricsOnly && !Core.cover(task.track).isEmpty())
            jobs.add(() -> Core.fetchArt(Core.cover(task.track)));
        if (jobs.isEmpty()) return true;
        for (Future<Object> future:extras.invokeAll(jobs,10,TimeUnit.SECONDS)) {
            if (task.transfer.canceled || future.isCancelled()) continue;
            try {
                Object result=future.get();
                if (result instanceof Bitmap) {
                    try (OutputStream out=new FileOutputStream(new File(tmp,"art"))) {
                        ((Bitmap)result).compress(Bitmap.CompressFormat.JPEG,86,out);
                    }
                } else if (result instanceof Object[]) {
                    Object[] pair=(Object[])result;
                    write(new File(tmp,pair[0]+".lyrics"),(JSONObject)pair[1]);
                }
            } catch (Exception ignored) { /* Optional metadata must not fail the audio. */ }
        }
        return false;
    }
}
