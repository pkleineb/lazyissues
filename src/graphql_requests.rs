use graphql_client::GraphQLQuery;
use regex::Regex;
use reqwest::{Client, header};

use proc_display::Display;

/// implements ListCollection for a type <T>, for accessing each individual, issue, pull request or
/// project
macro_rules! impl_ListCollection_for_T {
    ($T:ty, $item_identifier:ident, $query:ty, $query_fn:ident, $query_identifier:ident) => {
        impl $crate::ui::list_view::ListCollection for $T {
            type Query = $query;

            fn request(
                client: reqwest::Client,
                variables: $crate::graphql_requests::VariableStore,
            ) -> impl Future<
                Output = Result<reqwest::Response, Box<dyn std::error::Error + Send + Sync>>,
            > + Send {
                $query_fn(client, variables)
            }

            /// returns all items(issues, pull requests or projects) that are in the
            /// `ListCollection`
            fn get_items(&self) -> Vec<Box<dyn $crate::ui::list_view::ListItem>> {
                let mut items: Vec<Box<dyn $crate::ui::list_view::ListItem>> = Vec::new();
                if let Some(nodes) = &self.$item_identifier.nodes {
                    for node in nodes {
                        if let Some(item) = node {
                            items.push(Box::new(item.clone()));
                        }
                    }
                }
                items
            }

            fn len(&self) -> usize {
                let Some(nodes) = &self.$item_identifier.nodes else {
                    return 0;
                };

                let mut amount = 0;
                for node in nodes {
                    if node.is_some() {
                        amount += 1;
                    }
                }

                amount
            }
        }

        impl From<$query_identifier::ResponseData> for Option<$T> {
            fn from(value: $query_identifier::ResponseData) -> Option<$T> {
                value.repository
            }
        }
    };
}

macro_rules! perform_graphql_request {
    (
        $(#[$meta:meta])*
        $fn_name:ident => $request_module:ident, $request_type:ident, $end_point:ident
    ) => {
        $(#[$meta])*
        pub async fn $fn_name(
            client: reqwest::Client,
            variable_store: $crate::graphql_requests::VariableStore,
        ) -> Result<reqwest::Response, Box<dyn std::error::Error + Send + Sync>> {
            let variables = $request_module::Variables {
                repo_name: variable_store.repo_name,
                repo_owner: variable_store.repo_owner,
            };
            let request_body = $request_type::build_query(variables);

            client
                .post($end_point)
                .json(&request_body)
                .send()
                .await
                .map_err(Into::into)
        }
    };
}

/// `VariablesStore` stores all relevant variables for a graphql query
#[derive(Default)]
pub struct VariableStore {
    pub repo_name: String,
    pub repo_owner: String,
    pub issue_number: i64,
}

impl VariableStore {
    pub fn default_with_repo_info(active_remote: &str) -> Option<Self> {
        let repo_regex = match Regex::new(":(?<owner>.*)/(?<name>.*).git$") {
            Ok(reg) => reg,
            Err(error) => {
                log::debug!("Couldn't create regex because of error: {error}");
                return None;
            }
        };

        let repo_captures = repo_regex.captures(active_remote)?;

        Some(
            Self::default()
                .repo_name(repo_captures["name"].to_string())
                .repo_owner(repo_captures["owner"].to_string()),
        )
    }

    pub fn repo_name(mut self, repo_name: String) -> Self {
        self.repo_name = repo_name;
        self
    }

    pub fn repo_owner(mut self, repo_owner: String) -> Self {
        self.repo_owner = repo_owner;
        self
    }

    pub fn issue_number(mut self, issue_number: i64) -> Self {
        self.issue_number = issue_number;
        self
    }
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Display)]
pub enum GraphQLRequestError {
    #[display("{self.name}: Couldn't fetch variables for repository.")]
    FetchVariables,

    #[display("{self.name}: {0}")]
    HeaderValue(header::InvalidHeaderValue),

    #[display("{self.name}: {0}")]
    BuildClient(reqwest::Error),

    #[display("{self.name}: {0}")]
    SendRequest(Box<dyn std::error::Error + Send + Sync>),

    #[display("{self.name}: {0}")]
    GetText(reqwest::Error),

    #[display("{self.name}: {0}")]
    SerializeResponse(serde_json::Error),

    #[display("{self.name}: Graphlql response had errors: {}", {
        let mut error_str = "Send request: response had errors:".to_string();
        for error in errors {
            error_str += &format!("\n{error}");
        }
        error_str
    })]
    ResponseHasErrors(Vec<graphql_client::Error>),
}

impl std::error::Error for GraphQLRequestError {}

pub async fn send_request<T, U, F, Fut>(
    access_token: String,
    active_remote: String,
    request: F,
) -> Result<Option<T>, GraphQLRequestError>
where
    U: GraphQLQuery,
    Option<T>: From<U::ResponseData>,
    F: FnOnce(Client, VariableStore) -> Fut,
    Fut:
        Future<Output = Result<reqwest::Response, Box<dyn std::error::Error + Send + Sync>>> + Send,
{
    let variables = match VariableStore::default_with_repo_info(&active_remote) {
        Some(variables) => variables,
        None => {
            return Err(GraphQLRequestError::FetchVariables);
        }
    };

    let client = reqwest::Client::builder()
        .user_agent(format!("LazyIssues/{VERSION}"))
        .default_headers({
            let mut headers = header::HeaderMap::new();
            headers.insert(
                header::AUTHORIZATION,
                header::HeaderValue::from_str(&format!("Bearer {access_token}"))
                    .map_err(GraphQLRequestError::HeaderValue)?,
            );
            headers
        })
        .build()
        .map_err(GraphQLRequestError::BuildClient)?;

    let response = request(client, variables)
        .await
        .map_err(GraphQLRequestError::SendRequest)?;

    let text = response
        .text()
        .await
        .map_err(GraphQLRequestError::GetText)?;

    let response_body: graphql_client::Response<U::ResponseData> =
        serde_json::from_str(&text).map_err(GraphQLRequestError::SerializeResponse)?;

    if let Some(errors) = response_body.errors {
        let error = GraphQLRequestError::ResponseHasErrors(errors);

        return Err(error);
    }

    Ok(response_body.data.and_then(Into::into))
}

pub mod github {
    use ratatui::style::Color;
    use types::DateTime;

    use std::{future::Future, str::FromStr};

    use graphql_client::GraphQLQuery;

    use crate::ui::list_view::{ItemLabel, ListItem};

    const GITHUB_GRAPHQL_ENDPOINT: &str = "https://api.github.com/graphql";

    macro_rules! perform_request {
        (
            $(#[$meta:meta])*
            $fn_name:ident => $request_module:ident, $request_type:ident
        ) => {
            perform_graphql_request!(
                $(#[$meta])*
                $fn_name => $request_module, $request_type, GITHUB_GRAPHQL_ENDPOINT
            );
        };
    }

    // generic type declaration for graphql requests so that graphql_client does know what type to
    // downcast how and to what
    pub mod types {
        use chrono::Utc;
        use serde::{Deserialize, Serialize};

        #[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
        pub struct User(pub String);

        #[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
        pub struct DateTime(chrono::DateTime<Utc>);

        impl DateTime {
            pub fn to_str(&self, fmt: &str) -> String {
                self.0.format(fmt).to_string()
            }
        }
    }

    /// `IssuesQuery` represents the github issues query for querying all (first 100) issues in a
    /// github repository
    #[derive(GraphQLQuery)]
    #[graphql(
        schema_path = "src/graphql/schema.github.graphql",
        query_path = "src/graphql/queries.github.graphql",
        response_derives = "Debug, Clone, PartialEq",
        custom_scalars_module = "types"
    )]
    pub struct IssuesQuery;

    perform_request!(
        /// performs the issue query sending it to the server
        perform_issues_query => issues_query, IssuesQuery
    );

    impl_ListCollection_for_T!(
        issues_query::IssuesQueryRepository,
        issues,
        IssuesQuery,
        perform_issues_query,
        issues_query
    );

    impl ListItem for issues_query::IssuesQueryRepositoryIssuesNodes {
        /// gets the title of an issue of a repository
        fn get_title(&self) -> &str {
            &self.title
        }

        /// gets the number of an issue of a repository
        fn get_number(&self) -> i64 {
            self.number
        }

        /// checks whether or not the issue is closed in a repository
        fn is_closed(&self) -> bool {
            self.closed
        }

        /// gets the login(username) of the author of that issue
        fn get_author_login(&self) -> Option<&str> {
            self.author.as_ref().map(|author| &author.login[..])
        }

        /// gets the timestamp when the issue got created
        fn get_created_at(&self) -> &DateTime {
            &self.created_at
        }

        /// gets all labels of an issue
        fn get_labels(&self) -> Vec<ItemLabel> {
            let mut result = Vec::new();
            let Some(labels) = &self.labels else {
                return result;
            };

            let Some(nodes) = &labels.nodes else {
                return result;
            };

            for label in nodes.iter().flatten() {
                result.push(ItemLabel {
                    name: label.name.clone(),
                    color: Color::from_str(&format!("#{}", label.color))
                        .inspect_err(|err| {
                            log::error!(
                                "While parsing color from string for tag, encountered error:\n{err}"
                            );
                        })
                        .unwrap_or_default(),
                });
            }

            result
        }
    }

    /// `PullRequestsQuery` represents the github pull requests query for querying all (first 100)
    /// pull requests on a github repository
    #[derive(GraphQLQuery)]
    #[graphql(
        schema_path = "src/graphql/schema.github.graphql",
        query_path = "src/graphql/queries.github.graphql",
        response_derives = "Debug, Clone, PartialEq",
        custom_scalars_module = "types"
    )]
    pub struct PullRequestsQuery;

    perform_request!(
        /// performs the pull request query sending it to the server
        perform_pull_requests_query => pull_requests_query, PullRequestsQuery
    );

    impl_ListCollection_for_T!(
        pull_requests_query::PullRequestsQueryRepository,
        pull_requests,
        PullRequestsQuery,
        perform_pull_requests_query,
        pull_requests_query
    );

    impl ListItem for pull_requests_query::PullRequestsQueryRepositoryPullRequestsNodes {
        /// gets the title of the pull request
        fn get_title(&self) -> &str {
            &self.title
        }

        /// gets the number of the pull request
        fn get_number(&self) -> i64 {
            self.number
        }

        /// checks whether or not the pull request has been closed
        fn is_closed(&self) -> bool {
            self.closed
        }

        /// gets the login(username) of the author for that pull request
        fn get_author_login(&self) -> Option<&str> {
            self.author.as_ref().map(|author| &author.login[..])
        }

        /// gets the timestamp when the pull request was created
        fn get_created_at(&self) -> &DateTime {
            &self.created_at
        }

        /// gets all assigned labels for that pull request
        fn get_labels(&self) -> Vec<ItemLabel> {
            let mut result = Vec::new();
            let Some(labels) = &self.labels else {
                return result;
            };

            let Some(nodes) = &labels.nodes else {
                return result;
            };

            for label in nodes.iter().flatten() {
                result.push(ItemLabel {
                    name: label.name.clone(),
                    color: Color::from_str(&format!("#{}", label.color))
                        .inspect_err(|err| {
                            log::error!(
                                "While parsing color from string for tag, encountered error:\n{err}"
                            );
                        })
                        .unwrap_or_default(),
                });
            }

            result
        }
    }

    /// `ProjectsQuery` represents the github projects query for viewing all (first 100) projects a
    /// user on a specific github repository has
    #[derive(GraphQLQuery)]
    #[graphql(
        schema_path = "src/graphql/schema.github.graphql",
        query_path = "src/graphql/queries.github.graphql",
        response_derives = "Debug, Clone, PartialEq",
        custom_scalars_module = "types"
    )]
    pub struct ProjectsQuery;

    perform_request!(
        perform_projects_query => projects_query, ProjectsQuery
    );

    impl_ListCollection_for_T!(
        projects_query::ProjectsQueryRepository,
        projects_v2,
        ProjectsQuery,
        perform_projects_query,
        projects_query
    );

    impl ListItem for projects_query::ProjectsQueryRepositoryProjectsV2Nodes {
        /// gets the title of the project
        fn get_title(&self) -> &str {
            &self.title
        }

        /// gets the number of the project
        fn get_number(&self) -> i64 {
            self.number
        }

        /// checks wether or not the project is closed
        fn is_closed(&self) -> bool {
            self.closed
        }

        /// gets the login(username) of the author of the project
        fn get_author_login(&self) -> Option<&str> {
            self.creator.as_ref().map(|author| &author.login[..])
        }

        /// gets the timestamp when the project got created
        fn get_created_at(&self) -> &DateTime {
            &self.created_at
        }

        /// gets the labels of the project. Since projects don't have labels we return an empty
        /// vector
        fn get_labels(&self) -> Vec<ItemLabel> {
            vec![]
        }
    }

    /*
    /// `IssueDetailQuery` represents the detailed query about an issue like comments
    #[derive(GraphQLQuery)]
    #[graphql(
        schema_path = "src/graphql/schema.github.graphql",
        query_path = "src/graphql/queries.github.graphql",
        response_derives = "Debug, Clone, PartialEq",
        custom_scalars_module = "types"
    )]
    pub struct IssueDetailQuery;

    /// performs the `IssueDetailQuery` sending it to the server
    pub async fn perform_detail_issue_query(
        response_sender: mpsc::Sender<RepoData>,
        variable_store: VariableStore,
        access_token: String,
    ) -> Result<(), Box<dyn Error>> {
        let variables = issue_detail_query::Variables {
            repo_name: variable_store.repo_name,
            repo_owner: variable_store.repo_owner,
            issue_number: variable_store.issue_number,
        };
        let request_body = IssueDetailQuery::build_query(variables);

        let client = reqwest::Client::builder()
            .user_agent("LazyIssues/0.1.0")
            .default_headers({
                let mut headers = header::HeaderMap::new();
                headers.insert(
                    header::AUTHORIZATION,
                    header::HeaderValue::from_str(&format!("Bearer {access_token}"))?,
                );
                headers
            })
            .build()?;

        let response = client
            .post(GITHUB_GRAPHQL_ENDPOINT)
            .json(&request_body)
            .send()
            .await?;

        let text = response.text().await?;
        let response_body: Response<issue_detail_query::ResponseData> =
            serde_json::from_str(&text)?;
        if let Some(errors) = response_body.errors {
            log::debug!("Found errors in request: {:?}", errors);
        }

        match response_body.data {
            Some(data) => match data.repository {
                Some(repo) => match repo.issue {
                    Some(issue) => {
                        Ok(response_sender.send(RepoData::ItemDetails(Box::new(issue)))?)
                    }
                    None => Err("No issue in repository returned".into()),
                },
                None => Err("No repository returned for request".into()),
            },
            None => Err("No response data returned.".into()),
        }
    }

    // this is kinda shit ngl
    type RequestReturnType = Result<(), Box<dyn Error>>;

    pub fn perform_detail_issue_query_wrapper(
        response_sender: mpsc::Sender<RepoData>,
        variable_store: VariableStore,
        access_token: String,
    ) -> Pin<Box<dyn Future<Output = RequestReturnType> + Send>> {
        Box::pin(perform_detail_issue_query(
            response_sender,
            variable_store,
            access_token,
        ))
    }

    impl ListItem for issue_detail_query::IssueDetailQueryRepositoryIssue {
        fn get_title(&self) -> &str {
            &self.title
        }

        fn is_closed(&self) -> bool {
            self.closed
        }

        fn get_number(&self) -> i64 {
            self.number
        }

        fn get_labels(&self) -> Vec<String> {
            let mut result = Vec::new();

            let Some(labels) = &self.labels else {
                return result;
            };

            let Some(nodes) = &labels.nodes else {
                return result;
            };

            for label in nodes.iter().flatten() {
                result.push(label.name.clone());
            }

            result
        }

        fn get_created_at(&self) -> &DateTime {
            &self.created_at
        }

        fn get_author_login(&self) -> Option<&str> {
            self.author.as_ref().map(|author| &author.login[..])
        }
    }

    impl DetailItem for issue_detail_query::IssueDetailQueryRepositoryIssue {
        fn get_num_comments(&self) -> usize {
            self.comments
                .edges
                .iter()
                .flatten()
                .flatten()
                .flat_map(|edge| &edge.node)
                .count()
        }

        fn get_comments(&self) -> Vec<&dyn Comment> {
            let comments: Vec<_> = self
                .comments
                .edges
                .iter()
                .flatten()
                .flatten()
                .flat_map(|edge| &edge.node)
                .map(|node| node as &dyn Comment)
                .collect();
            comments
        }
    }

    impl Comment for issue_detail_query::IssueDetailQueryRepositoryIssue {
        fn get_body(&self) -> &str {
            &self.body
        }

        fn get_created_at(&self) -> &DateTime {
            &self.created_at
        }

        fn get_author_login(&self) -> Option<&str> {
            self.author.as_ref().map(|author| &author.login[..])
        }
    }

    impl DetailListItem for issue_detail_query::IssueDetailQueryRepositoryIssue {}

    impl Comment for issue_detail_query::IssueDetailQueryRepositoryIssueCommentsEdgesNode {
        fn get_author_login(&self) -> Option<&str> {
            self.author.as_ref().map(|author| &author.login[..])
        }

        fn get_created_at(&self) -> &DateTime {
            &self.created_at
        }

        fn get_body(&self) -> &str {
            &self.body
        }
    }
    */
}
