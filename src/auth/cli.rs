use super::*;
use std::io::Read;
/// 仅供容器内命令行调用。从标准输入限量读取密码。
pub async fn bootstrap(
    pool: &SqlitePool,
    username: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let password = read_bootstrap_password(std::io::stdin())?;
    if username.trim().is_empty() || username.chars().count() > 64 {
        return Err("invalid username".into());
    }
    let hashed = hash_cli_password(&password)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    let now = now_ms();
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,must_change_password,created_at_ms,updated_at_ms)VALUES(?,?,?,?,?,?,1,?,?)").bind(uuid::Uuid::new_v4().to_string()).bind(username.trim()).bind(normalize_username(username)).bind(username.trim()).bind(hashed).bind(if count==0{"admin"}else{"user"}).bind(now).bind(now).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn bootstrap_from_config(
    pool: &SqlitePool,
    password: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let has_users: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(pool)
        .await?;
    if !has_users {
        bootstrap_with_password(pool, "admin", password).await?;
    }
    Ok(())
}

fn read_bootstrap_password(input: impl Read) -> Result<String, Box<dyn std::error::Error>> {
    // 256 four-byte code points, optional CRLF, plus one byte to detect overflow.
    let mut bytes = Vec::with_capacity(1027);
    input.take(1027).read_to_end(&mut bytes)?;
    if bytes.len() > 1026 {
        return Err("password input is too long".into());
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    if bytes.len() > 1024 {
        return Err("password input is too long".into());
    }
    String::from_utf8(bytes).map_err(|_| "password input must be valid UTF-8".into())
}

async fn bootstrap_with_password(
    pool: &SqlitePool,
    username: &str,
    password: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    if username.is_empty() || username.chars().count() > 64 {
        return Err("invalid username".into());
    }
    let hashed = hash_cli_password(password)?;
    let now = now_ms();
    let owner = uuid::Uuid::new_v4().to_string();
    let mut tx = pool.begin().await?;
    let result = sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) SELECT ?,?,?,?,?,'admin',?,? WHERE NOT EXISTS (SELECT 1 FROM users)")
        .bind(&owner).bind(username).bind(normalize_username(username)).bind(username).bind(hashed).bind(now).bind(now).execute(&mut *tx).await?;
    if result.rows_affected() != 1 {
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

fn hash_cli_password(password: &str) -> Result<String, &'static str> {
    if !(12..=256).contains(&password.chars().count()) {
        return Err("password must contain 12–256 characters");
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| "password hashing failed")
}

pub async fn reset_local_admin_password(
    pool: &SqlitePool,
    password: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let hashed = hash_cli_password(password)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_ms();
    let user_id: String = sqlx::query_scalar(
        "UPDATE users SET password_hash=?,must_change_password=0,version=version+1,
         auth_version=auth_version+1,updated_at_ms=?
         WHERE username_normalized='admin' AND role='admin' AND active=1
         AND version < ? AND auth_version < 9223372036854775807 RETURNING id",
    )
    .bind(hashed)
    .bind(now)
    .bind(9_007_199_254_740_991_i64)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or("no active admin account named admin could be updated")?;
    sqlx::query(
        "UPDATE auth_sessions SET revoked_at_ms=? WHERE user_id=? AND revoked_at_ms IS NULL",
    )
    .bind(now)
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub fn stdin_password() -> Result<String, Box<dyn std::error::Error>> {
    read_bootstrap_password(std::io::stdin())
}
