// Fixture: System.out.println calls and a catch clause.

import java.util.ArrayList;
import java.util.List;

public class Repository {
    private final List<String> rows = new ArrayList<>();

    public void add(String row) {
        System.out.println("adding " + row);
        rows.add(row);
    }

    public String get(int index) {
        try {
            return rows.get(index);
        } catch (IndexOutOfBoundsException err) {
            System.out.println("no such row");
            return null;
        }
    }

    public int size() {
        return rows.size();
    }
}
