package music.nypm.watch;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.net.Uri;
import android.os.*;
import android.util.LruCache;
import android.widget.ImageView;

import org.json.*;
import java.io.*;
import java.net.*;
import java.util.*;
import java.util.concurrent.*;

final class Core {
    static { System.loadLibrary("watch_core"); }
    static final Handler main = new Handler(Looper.getMainLooper());
    static final ExecutorService workers = Executors.newFixedThreadPool(4);
    static final ExecutorService images = Executors.newFixedThreadPool(2);
    private static final LruCache<String,Bitmap> art = new LruCache<String,Bitmap>(3 * 1024 * 1024) {
        protected int sizeOf(String key, Bitmap value) { return value.getByteCount(); }
    };
    static File root;
    static SharedPreferences prefs;
    static Runnable listener;

    static void init(Context context) {
        root = context.getFilesDir();
        prefs = context.getSharedPreferences("watch", Context.MODE_PRIVATE);
    }
    static void changed() {
        main.post(() -> { if (listener != null) listener.run(); });
    }
    private static native String invoke(String dir, String route, String args, boolean write);

    static class Failure extends IOException {
        final int status;
        Failure(int code) { status = code; }
    }
    static JSONObject request(boolean write, String route, String... pairs) throws Exception {
        StringBuilder args = new StringBuilder();
        for (int i = 0; i < pairs.length; i += 2) {
            if (i > 0) args.append('&');
            args.append(pairs[i]).append('=').append(Uri.encode(pairs[i+1]));
        }
        String result = invoke(root.getAbsolutePath(),route,args.toString(),write);
        if (result == null) throw new Failure(0);
        JSONObject object = new JSONObject(result);
        if (object.has("failure")) throw new Failure(object.optInt("failure"));
        return object;
    }
    static JSONObject get(String route, String... args) throws Exception {
        return request(false,route,args);
    }
    static String field(JSONObject obj, String key) {
        return obj == null || obj.isNull(key) ? "" : obj.optString(key);
    }
    static String title(JSONObject obj) {
        String name = field(obj,"title");
        return name.isEmpty() ? field(obj,"name") : name;
    }
    static String artists(JSONObject obj) {
        JSONArray people = obj.optJSONArray("artists");
        StringJoiner result = new StringJoiner(" · ");
        if (people != null) for (int i=0; i<people.length(); i++) {
            result.add(title(people.optJSONObject(i)));
        }
        return result.toString();
    }
    static String cover(JSONObject obj) {
        if (obj == null) return "";
        for (String key : new String[]{"cover","picture","imageId","imageUrl","image"}) {
            String image = field(obj,key);
            if (!image.isEmpty()) return image;
        }
        return cover(obj.optJSONObject("album"));
    }
    static HttpURLConnection connect(String raw) throws Exception {
        URL url = new URL(raw);
        if (!"https".equals(url.getProtocol())) throw new IOException();
        HttpURLConnection c = (HttpURLConnection)url.openConnection();
        c.setUseCaches(false);
        c.setConnectTimeout(12000);
        c.setReadTimeout(60000);
        return c;
    }
    static void image(ImageView view, JSONObject item) {
        String key = cover(item);
        if (key.isEmpty()) return;
        view.setTag(key);
        Bitmap found = art.get(key);
        if (found != null) { view.setImageBitmap(found); return; }
        images.execute(() -> {
            try {
                Bitmap bmp = art.get(key);
                if (bmp == null) {
                    File local = Downloads.coverFile(item);
                    if (local != null && local.isFile()) bmp = BitmapFactory.decodeFile(local.getPath());
                    if (bmp == null) bmp = fetchArt(key);
                    if (bmp == null) return;
                    art.put(key,bmp);
                }
                Bitmap result = bmp;
                main.post(() -> {
                    if (key.equals(view.getTag())) view.setImageBitmap(result);
                });
            } catch (Exception ignored) { /* Keep the app mark on artwork failure. */ }
        });
    }
    static Bitmap fetchArt(String key) throws Exception {
        String src = key.startsWith("https:") ? key :
            new JSONObject(invoke(root.getAbsolutePath(),"image",key,false)).getString("url");
        HttpURLConnection c = connect(src);
        c.setReadTimeout(8000);
        try (InputStream in = c.getInputStream(); ByteArrayOutputStream bytes = new ByteArrayOutputStream()) {
            byte[] chunk = new byte[8192];
            int n;
            while ((n=in.read(chunk))!=-1) {
                if (bytes.size()+n > 2*1024*1024) return null;
                bytes.write(chunk,0,n);
            }
            byte[] data = bytes.toByteArray();
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inJustDecodeBounds=true;
            BitmapFactory.decodeByteArray(data,0,data.length,options);
            options.inJustDecodeBounds=false;
            while (Math.max(options.outWidth,options.outHeight)/options.inSampleSize > 512)
                options.inSampleSize *= 2;
            return BitmapFactory.decodeByteArray(data,0,data.length,options);
        } finally { c.disconnect(); }
    }
    static final String[] SOURCES = {"tidal","netease","qq","lrclib"};
    static String[] sources() {
        return prefs.getString("sources",String.join(",",SOURCES)).split(",");
    }
    static String quality(JSONObject media) {
        StringJoiner out = new StringJoiner(" · ");
        String q = field(media,"audioQuality");
        if (!q.isEmpty()) out.add(q);
        if (media.optInt("bitDepth") > 0) out.add(media.optInt("bitDepth")+" bit");
        if (media.optInt("sampleRate") > 0) out.add(media.optInt("sampleRate")+" Hz");
        return out.toString();
    }
    static Notification.Builder notification(Service service,String channel,String title) {
        NotificationManager nm = service.getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(channel,channel,NotificationManager.IMPORTANCE_LOW));
        Intent open = new Intent(service,MainActivity.class).setAction(channel);
        return new Notification.Builder(service,channel)
            .setContentTitle(title).setSmallIcon(R.drawable.icon)
            .setVisibility(Notification.VISIBILITY_SECRET)
            .setContentIntent(PendingIntent.getActivity(service,0,open,PendingIntent.FLAG_IMMUTABLE))
            .setOngoing(true);
    }
}
