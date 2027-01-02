package music.nypm.watch;

import java.nio.file.*;
import java.util.*;

// Match the actual JNI declaration, without loading a desktop substitute for Android.
final class Core {
    static native String invoke(String dir,String route,String args,boolean write);
}

public final class WatchTests {
    private static int assertions;
    private static void check(boolean result) {
        assertions++;
        if (!result) throw new AssertionError();
    }
    private static void order(){
        Order queue=new Order();
        check(queue.next(0,1,true)==-1);
        queue.select(1);
        check(queue.next(2,1,true)==-1);
        check(queue.next(2,1,false)==0);
        queue.repeat=1;
        check(queue.next(2,1,true)==0);
        queue.repeat=2;
        check(queue.next(2,1,true)==1);
        check(queue.next(2,1,false)==0);
        queue.repeat=0;
        queue.reverse=true;
        check(queue.next(2,1,true)==0);
        queue.select(0);
        check(queue.next(2,1,true)==-1);
        queue.shuffle=true;
        for (int size=1;size<=40;size++) {
            Set<Integer> played=new HashSet<>();
            queue.select(size/2);
            played.add(queue.index);
            for (int i=1;i<size;i++){
                queue.index=queue.next(size,1,true);
                check(queue.index>=0 && queue.index<size && played.add(queue.index));
            }
            check(queue.next(size,1,true)==-1);
            if (size>1){
                int last=queue.index;
                queue.index=queue.next(size,-1,false);
                check(queue.next(size,1,false)==last);
            }
        }
    }
    private static void dial(){
        for (int size:new int[]{320,390,454,466,480}){
            check(Dial.scroll(size,1)<0);
            check(Dial.scroll(size,-1)>0);
            check(Dial.scroll(size,0)==0);
            check(Math.abs(Dial.scroll(size,100))<size);
            check(Dial.px(size,466)==size);
            // Cover, transport buttons and tool row on the player fit the circle.
            for (int[] corner:new int[][]{{59,204},{173,86},{167,32},{123,154},{104,201}}){
                double radius=Math.hypot(Dial.px(size,corner[0]),Dial.px(size,corner[1]));
                check(radius<size/2.0);
            }
        }
        check(Dial.clock(-1).equals(Dial.clock(0)));
        check(Dial.clock(60000).startsWith("1:"));
    }
    private static void nativeBridge() throws Exception {
        System.loadLibrary("watch_core");
        Path work=Files.createTempDirectory("jni");
        try {
            String root=work.toString();
            check(Core.invoke(root,"health","",false).contains("\"status\":\"ok\""));
            check(Core.invoke(root,"settings","",false).contains("\"settings\":"));
            check(Core.invoke(root,"auth/device/start","",false).contains("\"failure\":405"));
            check(Core.invoke(root,"auth/official/start","",true).contains("\"failure\":409"));
            check(Core.invoke(root,"video/url","",false).contains("\"failure\":400"));
            check(Core.invoke(root,"playlist/delete","",true).contains("\"failure\":400"));
            check(Core.invoke(root,"","",false).contains("\"failure\":404"));
        } finally {
            try (java.util.stream.Stream<Path> files=Files.walk(work)) {
                files.sorted(Comparator.reverseOrder()).forEach(p->p.toFile().delete());
            }
        }
    }
    public static void main(String[] args) throws Exception {
        order();
        dial();
        nativeBridge();
        System.out.println("Checks passed: "+assertions);
    }
}
