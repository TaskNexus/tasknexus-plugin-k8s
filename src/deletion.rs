use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use sqlx::PgPool;

use crate::auth::{authenticate_request, require_k8s_permission};
use crate::{K8sPluginState, error_response, fetch_cluster_by_id, fetch_sync_source_json};

const FK_POLICY_SQL: &str = r#"
DO $$
DECLARE
    fk_record RECORD;
BEGIN
    FOR fk_record IN
        SELECT
            ns.nspname AS schema_name,
            cls.relname AS table_name,
            c.conname AS constraint_name,
            att.attname AS column_name,
            ref_cls.relname AS referenced_table_name,
            ref_att.attname AS referenced_column_name,
            c.condeferrable,
            c.condeferred
        FROM pg_constraint c
        JOIN pg_class cls ON cls.oid = c.conrelid
        JOIN pg_namespace ns ON ns.oid = cls.relnamespace
        JOIN pg_class ref_cls ON ref_cls.oid = c.confrelid
        JOIN pg_namespace ref_ns ON ref_ns.oid = ref_cls.relnamespace
        JOIN pg_attribute att ON att.attrelid = c.conrelid AND att.attnum = c.conkey[1]
        JOIN pg_attribute ref_att ON ref_att.attrelid = c.confrelid AND ref_att.attnum = c.confkey[1]
        WHERE c.contype = 'f'
          AND ns.nspname = 'public'
          AND ref_ns.nspname = 'public'
          AND c.confdeltype <> 'c'
          AND array_length(c.conkey, 1) = 1
          AND array_length(c.confkey, 1) = 1
          AND (cls.relname, att.attname, ref_cls.relname) IN (
              ('k8s_k8sprojectnamespacebinding', 'project_id', 'projects_project'),
              ('k8s_k8sprojectnamespacebinding', 'cluster_id', 'k8s_k8scluster')
          )
    LOOP
        EXECUTE format(
            'ALTER TABLE %I.%I DROP CONSTRAINT %I, ADD CONSTRAINT %I FOREIGN KEY (%I) REFERENCES public.%I(%I) ON DELETE CASCADE%s',
            fk_record.schema_name,
            fk_record.table_name,
            fk_record.constraint_name,
            fk_record.constraint_name,
            fk_record.column_name,
            fk_record.referenced_table_name,
            fk_record.referenced_column_name,
            CASE
                WHEN fk_record.condeferrable AND fk_record.condeferred THEN ' DEFERRABLE INITIALLY DEFERRED'
                WHEN fk_record.condeferrable THEN ' DEFERRABLE INITIALLY IMMEDIATE'
                ELSE ''
            END
        );
    END LOOP;

    FOR fk_record IN
        SELECT
            ns.nspname AS schema_name,
            cls.relname AS table_name,
            c.conname AS constraint_name,
            att.attname AS column_name,
            ref_cls.relname AS referenced_table_name,
            ref_att.attname AS referenced_column_name,
            c.condeferrable,
            c.condeferred
        FROM pg_constraint c
        JOIN pg_class cls ON cls.oid = c.conrelid
        JOIN pg_namespace ns ON ns.oid = cls.relnamespace
        JOIN pg_class ref_cls ON ref_cls.oid = c.confrelid
        JOIN pg_namespace ref_ns ON ref_ns.oid = ref_cls.relnamespace
        JOIN pg_attribute att ON att.attrelid = c.conrelid AND att.attnum = c.conkey[1]
        JOIN pg_attribute ref_att ON ref_att.attrelid = c.confrelid AND ref_att.attnum = c.confkey[1]
        WHERE c.contype = 'f'
          AND ns.nspname = 'public'
          AND ref_ns.nspname = 'public'
          AND c.confdeltype = 'a'
          AND array_length(c.conkey, 1) = 1
          AND array_length(c.confkey, 1) = 1
          AND NOT att.attnotnull
          AND (cls.relname, att.attname, ref_cls.relname) IN (
              ('k8s_k8scluster', 'sync_source_id', 'k8s_k8sgitlabsyncsource'),
              ('k8s_k8sauditlog', 'cluster_id', 'k8s_k8scluster'),
              ('k8s_k8sauditlog', 'project_id', 'projects_project'),
              ('k8s_k8sauditlog', 'operator_id', 'users_user')
          )
    LOOP
        EXECUTE format(
            'ALTER TABLE %I.%I DROP CONSTRAINT %I, ADD CONSTRAINT %I FOREIGN KEY (%I) REFERENCES public.%I(%I) ON DELETE SET NULL%s',
            fk_record.schema_name,
            fk_record.table_name,
            fk_record.constraint_name,
            fk_record.constraint_name,
            fk_record.column_name,
            fk_record.referenced_table_name,
            fk_record.referenced_column_name,
            CASE
                WHEN fk_record.condeferrable AND fk_record.condeferred THEN ' DEFERRABLE INITIALLY DEFERRED'
                WHEN fk_record.condeferrable THEN ' DEFERRABLE INITIALLY IMMEDIATE'
                ELSE ''
            END
        );
    END LOOP;
END $$;
"#;

pub async fn ensure_fk_on_delete_policies(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::raw_sql(FK_POLICY_SQL).execute(pool).await?;
    Ok(())
}

pub(crate) async fn purge_k8s_cluster(pool: &PgPool, cluster_id: i64) -> Result<(), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("UPDATE public.k8s_k8sauditlog SET cluster_id = NULL WHERE cluster_id = $1")
        .bind(cluster_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DELETE FROM public.k8s_k8sprojectnamespacebinding WHERE cluster_id = $1")
        .bind(cluster_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DELETE FROM public.k8s_k8scluster WHERE id = $1")
        .bind(cluster_id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn delete_cluster(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err(error) = purge_k8s_cluster(&state.pool, cluster_id).await {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("删除 Kubernetes 集群失败：{error}"),
        );
    }
    state
        .record_audit(
            None,
            None,
            Some(caller.id),
            "console",
            None,
            "",
            "K8sCluster",
            &cluster.slug,
            "cluster.delete",
            &format!("移除集群 {}", cluster.name),
            "",
            "",
            true,
            "",
        )
        .await;
    StatusCode::NO_CONTENT.into_response()
}

pub(crate) async fn delete_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(source_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let existing = match fetch_sync_source_json(&state.pool, source_id).await {
        Ok(item) => item,
        Err((status, message)) => return error_response(status, message),
    };
    let mut transaction = match state.pool.begin().await {
        Ok(tx) => tx,
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("开启删除 GitLab 同步源事务失败：{error}"),
            );
        }
    };
    if let Err(error) = sqlx::query(
        "UPDATE public.k8s_k8scluster SET sync_source_id = NULL WHERE sync_source_id = $1",
    )
    .bind(source_id)
    .execute(&mut *transaction)
    .await
    {
        let _ = transaction.rollback().await;
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("解除集群同步源关联失败：{error}"),
        );
    }
    if let Err(error) = sqlx::query("DELETE FROM public.k8s_k8sgitlabsyncsource WHERE id = $1")
        .bind(source_id)
        .execute(&mut *transaction)
        .await
    {
        let _ = transaction.rollback().await;
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("删除 GitLab 同步源失败：{error}"),
        );
    }
    if let Err(error) = transaction.commit().await {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("提交删除 GitLab 同步源事务失败：{error}"),
        );
    }
    state
        .record_audit(
            None,
            None,
            Some(caller.id),
            "console",
            None,
            "",
            "K8sGitLabSyncSource",
            existing["slug"].as_str().unwrap_or(""),
            "gitlab_sync.delete",
            &format!(
                "移除 GitLab 同步源 {}",
                existing["name"].as_str().unwrap_or("")
            ),
            "",
            "",
            true,
            "",
        )
        .await;
    StatusCode::NO_CONTENT.into_response()
}
