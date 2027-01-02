package android.accessibilityservice;
public final class GestureDescription {
    private GestureDescription() {}
    public static class Builder {
        public Builder addStroke(StrokeDescription strokeDescription) { throw new RuntimeException("outline"); }
        public GestureDescription build() { throw new RuntimeException("outline"); }
    }
    public static class StrokeDescription {
        public StrokeDescription(android.graphics.Path path, long startTime, long duration, boolean willContinue) {}
        public StrokeDescription continueStroke(android.graphics.Path path, long startTime, long duration, boolean willContinue) { throw new RuntimeException("outline"); }
    }
}
