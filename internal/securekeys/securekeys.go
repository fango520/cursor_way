package securekeys

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"io"
	"os"
	"runtime"
	"strings"
)

const prefix = "v1:"

func derive(secret string) []byte {
	sum := sha256.Sum256([]byte(secret))
	return sum[:]
}

func encrypt(value, secret string) (string, error) {
	block, err := aes.NewCipher(derive(secret))
	if err != nil {
		return "", err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return "", err
	}
	nonce := make([]byte, gcm.NonceSize())
	if _, err := io.ReadFull(rand.Reader, nonce); err != nil {
		return "", err
	}
	sealed := gcm.Seal(nonce, nonce, []byte(value), nil)
	return prefix + base64.RawStdEncoding.EncodeToString(sealed), nil
}

func decrypt(value, secret string) (string, error) {
	value = strings.TrimSpace(value)
	if !strings.HasPrefix(value, prefix) {
		return value, nil
	}
	encodedText := strings.TrimPrefix(value, prefix)
	var encoded []byte
	var err error
	for _, encoding := range []*base64.Encoding{base64.RawURLEncoding, base64.URLEncoding, base64.RawStdEncoding, base64.StdEncoding} {
		encoded, err = encoding.DecodeString(encodedText)
		if err == nil {
			break
		}
	}
	if err != nil {
		return "", err
	}
	block, err := aes.NewCipher(derive(secret))
	if err != nil {
		return "", err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return "", err
	}
	if len(encoded) < gcm.NonceSize() {
		return "", errors.New("加密 key 格式无效")
	}
	plain, err := gcm.Open(nil, encoded[:gcm.NonceSize()], encoded[gcm.NonceSize():], nil)
	if err != nil {
		return "", errors.New("加密 key 解密失败")
	}
	return string(plain), nil
}

func EncryptLocal(value string) (string, error) { return encrypt(value, localSecret()) }
func DecryptLocal(value string) (string, error) { return decrypt(value, localSecret()) }
func EncryptRemote(value, licenseToken, serverSecret string) (string, error) {
	return encrypt(value, strings.TrimSpace(serverSecret)+"|"+strings.TrimSpace(licenseToken))
}
func DecryptRemote(value, licenseToken, serverSecret string) (string, error) {
	return decrypt(value, strings.TrimSpace(serverSecret)+"|"+strings.TrimSpace(licenseToken))
}

func localSecret() string {
	host, _ := os.Hostname()
	user := os.Getenv("USERNAME")
	if user == "" {
		user = os.Getenv("USER")
	}
	return "cursor-way-local-key|" + runtime.GOOS + "|" + host + "|" + user
}
