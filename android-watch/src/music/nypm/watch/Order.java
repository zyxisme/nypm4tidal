package music.nypm.watch;

import java.util.*;

/** Positions (not track IDs) distinguish repeats of the same song. */
final class Order {
    int index, repeat;
    boolean shuffle, reverse;
    private final ArrayList<Integer> remaining = new ArrayList<>();
    private final ArrayDeque<Integer> history = new ArrayDeque<>();
    private int count = -1;
    private boolean lastShuffle;

    void select(int position) {
        index = position;
        count = -1;
        history.clear();
        remaining.clear();
    }

    int next(int size, int direction, boolean ended) {
        if (size<=0) return -1;
        if (ended && repeat==2) return index;
        if (!shuffle) {
            lastShuffle = false;
            int target=index+(reverse ? -direction : direction);
            if (ended && repeat==0 && (target<0 || target>=size)) return -1;
            return Math.floorMod(target,size);
        }
        if (count!=size || !lastShuffle) {
            count=size;
            lastShuffle=true;
            history.clear();
            refill(size);
        }
        if (direction<0 && !history.isEmpty()) {
            remaining.add(index);
            return history.pop();
        }
        if (remaining.isEmpty()) {
            if (ended && repeat==0) return -1;
            refill(size);
        }
        if (remaining.isEmpty()) return index;
        history.push(index);
        if (history.size()>size) history.removeLast();
        return remaining.remove(remaining.size()-1);
    }
    private void refill(int size) {
        remaining.clear();
        for (int i=0;i<size;i++) if (i!=index) remaining.add(i);
        Collections.shuffle(remaining);
    }
}
