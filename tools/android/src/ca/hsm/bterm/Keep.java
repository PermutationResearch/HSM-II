package ca.hsm.bterm;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.Base64;
import javax.crypto.Cipher;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.SecretKeySpec;
import org.json.JSONObject;
import static java.nio.charset.StandardCharsets.UTF_8;

/** Same authenticated Keep call as the iOS client, independent of the WebView. */
final class Keep {
    private final URL endpoint;
    private final SecretKeySpec key;
    private final SecureRandom random = new SecureRandom();

    Keep(String link) throws Exception {
        String[] parts = link.split("#");
        boolean invitation = Logic.invitation(link);
        String[] fields = parts[1].split("~");
        String path = invitation ? "pair" : "call" + (fields.length == 2 ? "/" + fields[1] : "");
        endpoint = new URL(parts[0] + path);
        String hex = invitation ? fields[0].substring(5) : fields[0];
        byte[] bytes = new byte[32];
        for (int i = 0; i < bytes.length; i++) {
            bytes[i] = (byte) Integer.parseInt(hex.substring(i * 2, i * 2 + 2), 16);
        }
        key = new SecretKeySpec(bytes, "AES");
    }

    String call(String op, String name, String data) throws Exception {
        JSONObject request = new JSONObject().put("op", op).put("name", name)
                .put("data", data).put("at", System.currentTimeMillis());
        byte[] iv = new byte[12];
        random.nextBytes(iv);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, key, new GCMParameterSpec(128, iv));
        cipher.updateAAD("keep-ask".getBytes(UTF_8));
        byte[] sealed = cipher.doFinal(request.toString().getBytes(UTF_8));
        byte[] body = Arrays.copyOf(iv, iv.length + sealed.length);
        System.arraycopy(sealed, 0, body, iv.length, sealed.length);
        HttpURLConnection connection = (HttpURLConnection) endpoint.openConnection();
        connection.setInstanceFollowRedirects(false);
        connection.setConnectTimeout(4000);
        connection.setReadTimeout(4000);
        connection.setDoOutput(true);
        try {
            try (OutputStream stream = connection.getOutputStream()) {
                stream.write(Base64.getEncoder().encode(body));
            }
            if (connection.getResponseCode() != 200) throw new IOException("Call rejected");
            try (InputStream stream = connection.getInputStream()) {
                java.io.ByteArrayOutputStream buffer = new java.io.ByteArrayOutputStream();
                byte[] chunk = new byte[4096];
                for (int n; (n = stream.read(chunk)) != -1;) {
                    if (buffer.size() + n > 4 * 1024 * 1024) throw new IOException("Oversize reply");
                    buffer.write(chunk, 0, n);
                }
                byte[] reply = Base64.getDecoder().decode(buffer.toByteArray());
                cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, reply, 0, 12));
                String aad = "keep-answer " + Base64.getEncoder().encodeToString(iv);
                cipher.updateAAD(aad.getBytes(UTF_8));
                JSONObject answer = new JSONObject(new String(cipher.doFinal(reply, 12, reply.length - 12), UTF_8));
                if (!answer.getBoolean("ok")) throw new IOException("Call refused");
                return answer.getString("text");
            }
        } finally {
            connection.disconnect();
        }
    }
}
