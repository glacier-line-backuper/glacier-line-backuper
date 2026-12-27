package android.app;
import android.accessibilityservice.AccessibilityServiceInfo;
import android.os.Looper;
import android.view.InputEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import java.util.concurrent.TimeoutException;
public class UiAutomation {
    public UiAutomation(Looper looper, IUiAutomationConnection connection) {}
    public void connect() {}
    public void disconnect() {}
    public AccessibilityServiceInfo getServiceInfo() { return null; }
    public void setServiceInfo(AccessibilityServiceInfo info) {}
    public void waitForIdle(long quiet, long wait) throws TimeoutException {}
    public AccessibilityNodeInfo getRootInActiveWindow() { return null; }
    public boolean injectInputEvent(InputEvent event, boolean sync) { return false; }
    public interface OnAccessibilityEventListener {
        void onAccessibilityEvent(android.view.accessibility.AccessibilityEvent event);
    }
    public void setOnAccessibilityEventListener(OnAccessibilityEventListener listener) {}
}
