package app.viadns;

final class Engine {
    static {
        System.loadLibrary("viadns");
    }

    private Engine() {}

    /** Takes ownership of the detached VPN interface descriptor. */
    static native boolean start(int fd);

    static native void stop();
}
