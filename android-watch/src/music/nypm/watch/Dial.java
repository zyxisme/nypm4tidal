package music.nypm.watch;

/** Unitless layout and event math shared with the host-side checks. */
final class Dial {
    static int px(int diameter,float units) { return Math.round(diameter*units/466f); }
    static int scroll(int diameter,float delta) {
        return Math.round(-Math.max(-4f,Math.min(4f,delta))*px(diameter,72));
    }
    static String clock(int ms) {
        int s=Math.max(0,ms/1000);
        return (s/60)+":"+(s%60<10?"0":"")+(s%60);
    }
}
