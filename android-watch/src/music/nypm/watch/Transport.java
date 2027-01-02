package music.nypm.watch;

import org.json.*;
import java.io.*;
import java.net.HttpURLConnection;

/** Both downloads and fragmented playback must reach EOF for every part. */
final class Transport {
    volatile boolean canceled;
    private volatile HttpURLConnection active;

    void cancel() {
        canceled = true;
        HttpURLConnection c = active;
        if (c != null) Core.workers.execute(c::disconnect);
    }
    void copy(JSONObject media, File dest) throws Exception {
        try (FileOutputStream out = new FileOutputStream(dest)) {
            if (!Core.field(media,"url").isEmpty()) {
                part(media.getString("url"),out);
            } else {
                JSONArray segments = media.getJSONArray("segments");
                if (segments.length()==0) throw new IOException();
                part(media.getString("init"),out);
                for (int i=0; i<segments.length(); i++)
                    part(segments.getJSONObject(i).getString("url"),out);
            }
            out.getFD().sync();
        }
    }
    private void part(String url,OutputStream out) throws Exception {
        if (canceled) throw new InterruptedIOException();
        HttpURLConnection connection = active = Core.connect(url);
        connection.setRequestProperty("Accept-Encoding","identity");
        try {
            if (canceled) throw new InterruptedIOException();
            if (connection.getResponseCode()!=200) throw new IOException();
            long expected = connection.getContentLengthLong(), received = 0;
            try (InputStream in = connection.getInputStream()) {
                byte[] chunk = new byte[32768];
                int n;
                while ((n=in.read(chunk))!=-1) {
                    if (canceled) throw new InterruptedIOException();
                    out.write(chunk,0,n);
                    received += n;
                }
            }
            if (received==0 || (expected>=0 && expected!=received)) throw new EOFException();
        } finally {
            connection.disconnect();
            active=null;
        }
    }
}
