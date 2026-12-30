package app.viadns;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.net.VpnService;
import android.os.Build;
import android.os.Bundle;
import android.view.Gravity;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

public final class MainActivity extends Activity {
    private static final int REQUEST_VPN = 1;
    private static final int BACKGROUND = Color.rgb(29, 16, 36);
    private static final int ACCENT = Color.rgb(201, 58, 124);
    private static final int IDLE = Color.rgb(61, 44, 72);

    private TextView status;
    private Button toggle;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);

        ImageView logo = new ImageView(this);
        logo.setImageResource(R.drawable.logo);

        status = new TextView(this);
        status.setTextColor(Color.WHITE);
        status.setTextSize(18);
        status.setGravity(Gravity.CENTER);

        toggle = new Button(this);
        toggle.setTextColor(Color.WHITE);
        toggle.setTextSize(20);
        toggle.setAllCaps(false);
        toggle.setStateListAnimator(null);
        toggle.setOnClickListener(v -> onToggle());

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER);
        root.setBackgroundColor(BACKGROUND);
        root.addView(logo, size(168, 168, 0));
        root.addView(status, size(LinearLayout.LayoutParams.MATCH_PARENT, 72, 24));
        root.addView(toggle, size(168, 168, 24));
        setContentView(root);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 0);
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        ViaVpnService.setListener(() -> runOnUiThread(this::render));
        render();
    }

    @Override
    protected void onStop() {
        ViaVpnService.setListener(null);
        super.onStop();
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request == REQUEST_VPN && result == RESULT_OK) {
            startForegroundService(new Intent(this, ViaVpnService.class));
        }
    }

    private void onToggle() {
        if (ViaVpnService.isRunning()) {
            startService(new Intent(this, ViaVpnService.class).setAction(ViaVpnService.ACTION_STOP));
            return;
        }
        Intent consent = VpnService.prepare(this);
        if (consent != null) {
            startActivityForResult(consent, REQUEST_VPN);
        } else {
            startForegroundService(new Intent(this, ViaVpnService.class));
        }
    }

    private void render() {
        boolean on = ViaVpnService.isRunning();
        status.setText(on ? "ViaDNS is on\nTraffic goes straight to the site" : "ViaDNS is off");
        toggle.setText(on ? "Turn off" : "Turn on");
        GradientDrawable circle = new GradientDrawable();
        circle.setShape(GradientDrawable.OVAL);
        circle.setColor(on ? ACCENT : IDLE);
        toggle.setBackground(circle);
    }

    private LinearLayout.LayoutParams size(int widthDp, int heightDp, int topMarginDp) {
        float density = getResources().getDisplayMetrics().density;
        int width = widthDp < 0 ? widthDp : Math.round(widthDp * density);
        LinearLayout.LayoutParams params =
                new LinearLayout.LayoutParams(width, Math.round(heightDp * density));
        params.topMargin = Math.round(topMarginDp * density);
        return params;
    }
}
